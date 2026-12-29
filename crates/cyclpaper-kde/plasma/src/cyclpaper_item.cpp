#include "cyclpaper_item.h"

#include <QImage>
#include <QQuickWindow>
#include <QSGSimpleTextureNode>
#include <QSGTexture>
#include <QUrl>
#include <QWindow>

#include <algorithm>
#include <cmath>

CyclpaperItem::CyclpaperItem(QQuickItem *parent)
    : QQuickItem(parent) {
    setFlag(ItemHasContents, true);
    m_timer.setTimerType(Qt::PreciseTimer);
    connect(&m_timer, &QTimer::timeout, this, &CyclpaperItem::onTick);
}

CyclpaperItem::~CyclpaperItem() {
    QObject::disconnect(m_windowVisibleConn);
    QObject::disconnect(m_windowVisibilityConn);
    m_timer.stop();
    if (m_host != nullptr) {
        cyclpaper_kde_host_free(m_host);
        m_host = nullptr;
    }
}

bool CyclpaperItem::isPaused() const {
    return m_host == nullptr || cyclpaper_kde_host_is_paused(m_host);
}

QString CyclpaperItem::normalizePath(const QString &raw) {
    const QString trimmed = raw.trimmed();
    if (trimmed.isEmpty()) {
        return {};
    }
    if (trimmed.startsWith(QStringLiteral("file://"))) {
        const QUrl url(trimmed);
        if (url.isLocalFile()) {
            return url.toLocalFile();
        }
    }
    return trimmed;
}

void CyclpaperItem::setSourcePath(const QString &path) {
    const QString normalized = normalizePath(path);
    if (m_sourcePath == normalized) {
        return;
    }
    m_sourcePath = normalized;
    emit sourcePathChanged();
    if (m_completed) {
        if (m_host != nullptr && !m_sourcePath.isEmpty()) {
            char err[512] = {};
            const QByteArray pBytes = m_sourcePath.toUtf8();
            const QByteArray vBytes = m_variant.toUtf8();
            const bool ok = cyclpaper_kde_host_apply(
                m_host,
                pBytes.constData(),
                vBytes.isEmpty() ? nullptr : vBytes.constData(),
                err,
                sizeof(err)
            );
            setLastError(ok ? QString() : QString::fromUtf8(err));
            update();
        } else {
            rebuildHost();
        }
    }
}

void CyclpaperItem::setVariant(const QString &variant) {
    const QString trimmed = variant.trimmed();
    if (m_variant == trimmed) {
        return;
    }
    m_variant = trimmed;
    emit variantChanged();
    if (m_completed && m_host != nullptr && !m_sourcePath.isEmpty()) {
        char err[512] = {};
        const QByteArray vBytes = m_variant.toUtf8();
        const bool ok = cyclpaper_kde_host_apply(
            m_host,
            nullptr,
            vBytes.isEmpty() ? nullptr : vBytes.constData(),
            err,
            sizeof(err)
        );
        setLastError(ok ? QString() : QString::fromUtf8(err));
        update();
    }
}

void CyclpaperItem::setSocketPath(const QString &socketPath) {
    const QString normalized = normalizePath(socketPath);
    if (m_socketPath == normalized) {
        return;
    }
    m_socketPath = normalized;
    emit socketPathChanged();
    if (m_completed) {
        rebuildHost();
    }
}

void CyclpaperItem::setFpsCap(int fpsCap) {
    const int clamped = std::clamp(fpsCap, 1, 240);
    if (m_fpsCap == clamped) {
        return;
    }
    m_fpsCap = clamped;
    emit fpsCapChanged();
    updateTimerInterval();
    if (m_completed) {
        rebuildHost();
    }
}

void CyclpaperItem::setEnableIpc(bool enable) {
    if (m_enableIpc == enable) {
        return;
    }
    m_enableIpc = enable;
    emit enableIpcChanged();
    if (m_completed) {
        rebuildHost();
    }
}

void CyclpaperItem::setPauseOnOccluded(bool pause) {
    if (m_pauseOnOccluded == pause) {
        return;
    }
    m_pauseOnOccluded = pause;
    emit pauseOnOccludedChanged();
    if (m_completed) {
        rebuildHost();
    }
}

void CyclpaperItem::setSmooth(bool smooth) {
    if (m_smooth == smooth) {
        return;
    }
    m_smooth = smooth;
    emit smoothChanged();
    update();
}

void CyclpaperItem::setLastError(const QString &err) {
    if (m_lastError == err) {
        return;
    }
    m_lastError = err;
    emit lastErrorChanged();
}

void CyclpaperItem::componentComplete() {
    QQuickItem::componentComplete();
    m_completed = true;
    connectWindow(window());
    rebuildHost();
}

void CyclpaperItem::itemChange(ItemChange change, const ItemChangeData &value) {
    QQuickItem::itemChange(change, value);
    if (change == ItemSceneChange) {
        connectWindow(value.window);
        updateOcclusion();
    } else if (change == ItemVisibleHasChanged) {
        updateOcclusion();
    }
}

void CyclpaperItem::connectWindow(QQuickWindow *win) {
    if (m_connectedWindow == win) {
        return;
    }
    QObject::disconnect(m_windowVisibleConn);
    QObject::disconnect(m_windowVisibilityConn);
    m_connectedWindow = win;
    if (win != nullptr) {
        m_windowVisibleConn = connect(
            win,
            &QWindow::visibleChanged,
            this,
            &CyclpaperItem::updateOcclusion
        );
        m_windowVisibilityConn = connect(
            win,
            &QWindow::visibilityChanged,
            this,
            &CyclpaperItem::updateOcclusion
        );
    }
}

void CyclpaperItem::updateOcclusion() {
    const QQuickWindow *win = window();
    const bool windowVisible = win != nullptr
        && win->isVisible()
        && win->visibility() != QWindow::Hidden
        && win->visibility() != QWindow::Minimized;
    const bool occluded = !(isVisible() && windowVisible);
    const bool wasOccluded = m_occluded;
    m_occluded = occluded;

    if (m_host == nullptr) {
        return;
    }
    cyclpaper_kde_host_set_occluded(m_host, occluded);
    if (wasOccluded && !occluded) {
        m_elapsed.restart();
        update();
    }
}

void CyclpaperItem::updateTimerInterval() {
    const int intervalMs = std::max(1, static_cast<int>(std::lround(1000.0 / m_fpsCap)));
    m_timer.setInterval(intervalMs);
}

void CyclpaperItem::rebuildHost() {
    m_timer.stop();
    if (m_host != nullptr) {
        cyclpaper_kde_host_free(m_host);
        m_host = nullptr;
    }

    char err[512] = {};
    const QByteArray pathBytes = m_sourcePath.toUtf8();
    const QByteArray variantBytes = m_variant.toUtf8();
    const QByteArray sockBytes = m_socketPath.toUtf8();

    m_host = cyclpaper_kde_host_new(
        pathBytes.isEmpty() ? nullptr : pathBytes.constData(),
        variantBytes.isEmpty() ? nullptr : variantBytes.constData(),
        sockBytes.isEmpty() ? nullptr : sockBytes.constData(),
        static_cast<uint32_t>(m_fpsCap),
        m_pauseOnOccluded,
        m_enableIpc,
        err,
        sizeof(err)
    );

    const bool ipcNow = m_host != nullptr && cyclpaper_kde_host_ipc_active(m_host);
    if (m_ipcActive != ipcNow) {
        m_ipcActive = ipcNow;
        emit ipcActiveChanged();
    }

    if (m_host == nullptr) {
        setLastError(QString::fromUtf8(err));
        update();
        return;
    }

    setLastError(QString());
    updateOcclusion();
    updateTimerInterval();
    m_elapsed.restart();
    m_timer.start();
    update();
}

void CyclpaperItem::onTick() {
    if (m_host == nullptr) {
        m_timer.stop();
        return;
    }
    const double dt = std::min(static_cast<double>(m_elapsed.restart()) / 1000.0, 0.25);
    const bool keepRunning = cyclpaper_kde_host_tick(m_host, dt);
    if (!keepRunning) {
        m_timer.stop();
        return;
    }
    if (!m_pauseOnOccluded || !m_occluded) {
        update();
    }
}

QSGNode *CyclpaperItem::updatePaintNode(QSGNode *oldNode, UpdatePaintNodeData *) {
    if (m_host == nullptr || window() == nullptr || width() <= 0.0 || height() <= 0.0) {
        delete oldNode;
        return nullptr;
    }

    cyclpaper_kde_frame_t frame{};
    if (!cyclpaper_kde_host_render(m_host, &frame) || frame.rgba == nullptr || frame.width == 0 || frame.height == 0) {
        delete oldNode;
        return nullptr;
    }

    const QImage img(
        frame.rgba,
        static_cast<int>(frame.width),
        static_cast<int>(frame.height),
        static_cast<qsizetype>(frame.stride),
        QImage::Format_RGBA8888
    );

    auto *node = static_cast<QSGSimpleTextureNode *>(oldNode);
    if (node == nullptr) {
        node = new QSGSimpleTextureNode();
        node->setOwnsTexture(true);
    }

    QSGTexture *tex = window()->createTextureFromImage(img);
    node->setTexture(tex);
    node->setFiltering(m_smooth ? QSGTexture::Linear : QSGTexture::Nearest);
    node->setRect(boundingRect());

    // Aspect-fill ("cover") crop computed in source texture coordinates.
    const qreal imgW = static_cast<qreal>(frame.width);
    const qreal imgH = static_cast<qreal>(frame.height);
    const qreal itemAspect = width() / height();
    const qreal imgAspect = imgW / imgH;

    QRectF srcRect;
    if (imgAspect > itemAspect) {
        const qreal srcW = imgH * itemAspect;
        srcRect = QRectF((imgW - srcW) * 0.5, 0.0, srcW, imgH);
    } else {
        const qreal srcH = imgW / itemAspect;
        srcRect = QRectF(0.0, (imgH - srcH) * 0.5, imgW, srcH);
    }
    node->setSourceRect(srcRect);
    return node;
}
