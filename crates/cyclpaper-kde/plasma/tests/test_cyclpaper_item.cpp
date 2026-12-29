#include <QCoreApplication>
#include <QDir>
#include <QFile>
#include <QImage>
#include <QJsonDocument>
#include <QJsonObject>
#include <QLocalSocket>
#include <QQuickWindow>
#include <QTemporaryDir>
#include <QtTest>

#include "cyclpaper_item.h"

namespace {

QString writeTestScene(const QString &dirPath) {
    QImage img(2, 2, QImage::Format_Indexed8);
    img.setColorTable({
        qRgb(10, 20, 30),
        qRgb(40, 50, 60),
        qRgb(70, 80, 90),
    });
    img.setPixel(0, 0, 0);
    img.setPixel(1, 0, 1);
    img.setPixel(0, 1, 2);
    img.setPixel(1, 1, 0);

    const QString pngPath = QDir(dirPath).filePath(QStringLiteral("scene.png"));
    if (!img.save(pngPath, "PNG")) {
        return {};
    }

    const QString manifestPath = QDir(dirPath).filePath(QStringLiteral("manifest.json"));
    QFile f(manifestPath);
    if (!f.open(QIODevice::WriteOnly | QIODevice::Truncate)) {
        return {};
    }
    const QByteArray manifest = R"({
  "version": 1,
  "image": "scene.png",
  "cycles": [
    { "name": "flow", "start": 1, "end": 2, "rate_hz": 10.0, "mode": "forward" }
  ]
})";
    if (f.write(manifest) != manifest.size()) {
        return {};
    }
    return manifestPath;
}

double queryIpcPhase(const QString &socketPath) {
    QLocalSocket sock;
    sock.connectToServer(socketPath);
    if (!sock.waitForConnected(1000)) {
        return -1.0;
    }
    sock.write("{\"version\":1,\"request\":{\"cmd\":\"status\"}}\n");
    sock.flush();

    QByteArray line;
    QElapsedTimer deadline;
    deadline.start();
    while (!line.contains('\n') && deadline.elapsed() < 2000) {
        QCoreApplication::processEvents();
        if (sock.waitForReadyRead(20)) {
            line.append(sock.readAll());
        }
    }

    const QJsonDocument doc = QJsonDocument::fromJson(line.trimmed());
    if (!doc.isObject()) {
        return -1.0;
    }
    const QJsonObject resp = doc.object().value(QStringLiteral("response")).toObject();
    const QJsonObject info = resp.value(QStringLiteral("status_info")).toObject();
    return info.value(QStringLiteral("phase")).toDouble(-1.0);
}

} // namespace

class TestCyclpaperItem : public QObject {
    Q_OBJECT

private slots:
    void unpausesAndAnimatesWhenWindowShownAfterComponentComplete() {
        QTemporaryDir tmp;
        QVERIFY(tmp.isValid());
        const QString scenePath = writeTestScene(tmp.path());
        QVERIFY(!scenePath.isEmpty());
        const QString sockPath = tmp.filePath(QStringLiteral("startup.sock"));

        // Mirror Plasma DesktopView startup: window exists but is hidden when item completes.
        QQuickWindow window;
        window.resize(320, 200);
        QVERIFY(!window.isVisible());

        CyclpaperItem item;
        item.setParentItem(window.contentItem());
        item.setSize(QSizeF(320, 200));
        item.setSourcePath(scenePath);
        item.setSocketPath(sockPath);
        item.setEnableIpc(true);
        item.setPauseOnOccluded(true);
        item.setFpsCap(60);
        static_cast<QQmlParserStatus *>(&item)->componentComplete();

        QCOMPARE(item.lastError(), QString());
        QVERIFY(item.ipcActive());
        QVERIFY(item.isPaused());

        // Even while timer ticks on the hidden window, phase stays frozen at 0.
        QTest::qWait(80);
        QCOMPARE(queryIpcPhase(sockPath), 0.0);

        // Plasma shows the DesktopView after componentComplete().
        window.show();
        QCoreApplication::processEvents();
        QVERIFY(window.isVisible());
        QVERIFY(!item.isPaused());

        // Animation must now advance phase.
        QTest::qWait(120);
        const double phaseAfterShow = queryIpcPhase(sockPath);
        QVERIFY2(phaseAfterShow > 0.0, qPrintable(QString("expected phase > 0, got %1").arg(phaseAfterShow)));

        // Hiding the window pauses again; showing resumes.
        window.hide();
        QCoreApplication::processEvents();
        QVERIFY(item.isPaused());

        window.show();
        QCoreApplication::processEvents();
        QVERIFY(!item.isPaused());
    }

    void tracksWindowReparentingAndItemVisibility() {
        QTemporaryDir tmp;
        QVERIFY(tmp.isValid());
        const QString scenePath = writeTestScene(tmp.path());
        QVERIFY(!scenePath.isEmpty());

        CyclpaperItem item;
        item.setSourcePath(scenePath);
        item.setEnableIpc(false);
        item.setPauseOnOccluded(true);
        static_cast<QQmlParserStatus *>(&item)->componentComplete();
        QCOMPARE(item.lastError(), QString());
        QVERIFY(item.isPaused());

        QQuickWindow win1;
        win1.resize(200, 200);
        win1.show();
        QCoreApplication::processEvents();

        item.setParentItem(win1.contentItem());
        QCoreApplication::processEvents();
        QVERIFY(!item.isPaused());

        item.setVisible(false);
        QCoreApplication::processEvents();
        QVERIFY(item.isPaused());

        item.setVisible(true);
        QCoreApplication::processEvents();
        QVERIFY(!item.isPaused());

        // Reparent to a hidden window -> occluded; hiding old window must not affect new window.
        QQuickWindow win2;
        win2.resize(200, 200);
        item.setParentItem(win2.contentItem());
        QCoreApplication::processEvents();
        QVERIFY(item.isPaused());

        win2.show();
        QCoreApplication::processEvents();
        QVERIFY(!item.isPaused());

        win1.hide();
        QCoreApplication::processEvents();
        QVERIFY(!item.isPaused());

        item.setParentItem(nullptr);
        QCoreApplication::processEvents();
        QVERIFY(item.isPaused());
    }
};

QTEST_MAIN(TestCyclpaperItem)
#include "test_cyclpaper_item.moc"
