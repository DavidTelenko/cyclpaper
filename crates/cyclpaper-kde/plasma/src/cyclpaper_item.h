#pragma once

#include <QElapsedTimer>
#include <QMetaObject>
#include <QPointer>
#include <QQuickItem>
#include <QString>
#include <QTimer>
#include <qqmlregistration.h>

#include "cyclpaper_kde.h"

class QQuickWindow;

class CyclpaperItem : public QQuickItem {
    Q_OBJECT
    QML_ELEMENT

    Q_PROPERTY(QString sourcePath READ sourcePath WRITE setSourcePath NOTIFY sourcePathChanged)
    Q_PROPERTY(QString variant READ variant WRITE setVariant NOTIFY variantChanged)
    Q_PROPERTY(QString socketPath READ socketPath WRITE setSocketPath NOTIFY socketPathChanged)
    Q_PROPERTY(int fpsCap READ fpsCap WRITE setFpsCap NOTIFY fpsCapChanged)
    Q_PROPERTY(bool enableIpc READ enableIpc WRITE setEnableIpc NOTIFY enableIpcChanged)
    Q_PROPERTY(bool pauseOnOccluded READ pauseOnOccluded WRITE setPauseOnOccluded NOTIFY pauseOnOccludedChanged)
    Q_PROPERTY(bool smooth READ smooth WRITE setSmooth NOTIFY smoothChanged)
    Q_PROPERTY(bool ipcActive READ ipcActive NOTIFY ipcActiveChanged)
    Q_PROPERTY(QString lastError READ lastError NOTIFY lastErrorChanged)

public:
    explicit CyclpaperItem(QQuickItem *parent = nullptr);
    ~CyclpaperItem() override;

    QString sourcePath() const { return m_sourcePath; }
    void setSourcePath(const QString &path);

    QString variant() const { return m_variant; }
    void setVariant(const QString &variant);

    QString socketPath() const { return m_socketPath; }
    void setSocketPath(const QString &socketPath);

    int fpsCap() const { return m_fpsCap; }
    void setFpsCap(int fpsCap);

    bool enableIpc() const { return m_enableIpc; }
    void setEnableIpc(bool enable);

    bool pauseOnOccluded() const { return m_pauseOnOccluded; }
    void setPauseOnOccluded(bool pause);

    bool smooth() const { return m_smooth; }
    void setSmooth(bool smooth);

    bool ipcActive() const { return m_ipcActive; }
    bool isPaused() const;
    QString lastError() const { return m_lastError; }

signals:
    void sourcePathChanged();
    void variantChanged();
    void socketPathChanged();
    void fpsCapChanged();
    void enableIpcChanged();
    void pauseOnOccludedChanged();
    void smoothChanged();
    void ipcActiveChanged();
    void lastErrorChanged();

protected:
    void componentComplete() override;
    void itemChange(ItemChange change, const ItemChangeData &value) override;
    QSGNode *updatePaintNode(QSGNode *oldNode, UpdatePaintNodeData *data) override;

private slots:
    void onTick();
    void updateOcclusion();

private:
    void connectWindow(QQuickWindow *win);
    void rebuildHost();
    void updateTimerInterval();
    void setLastError(const QString &err);

    static QString normalizePath(const QString &raw);

    cyclpaper_kde_host_t *m_host = nullptr;
    QPointer<QQuickWindow> m_connectedWindow;
    QMetaObject::Connection m_windowVisibleConn;
    QMetaObject::Connection m_windowVisibilityConn;
    QTimer m_timer;
    QElapsedTimer m_elapsed;

    QString m_sourcePath;
    QString m_variant;
    QString m_socketPath;
    int m_fpsCap = 60;
    bool m_enableIpc = true;
    bool m_pauseOnOccluded = true;
    bool m_smooth = false;
    bool m_ipcActive = false;
    bool m_occluded = false;
    bool m_completed = false;
    QString m_lastError;
};
