import QtQuick
import QtQuick.Controls as QQC2
import org.kde.plasma.plasmoid
import org.cyclpaper.kde as Cyclpaper

WallpaperItem {
    id: root

    Rectangle {
        anchors.fill: parent
        color: "#000000"

        Cyclpaper.CyclpaperItem {
            id: host
            anchors.fill: parent
            sourcePath: root.configuration.SourcePath
            variant: root.configuration.Variant
            socketPath: root.configuration.SocketPath
            fpsCap: root.configuration.FpsCap
            enableIpc: root.configuration.EnableIpc
            pauseOnOccluded: root.configuration.PauseOnOccluded
            smooth: root.configuration.Smooth
        }

        QQC2.Label {
            anchors.centerIn: parent
            width: Math.min(parent.width * 0.7, 520)
            horizontalAlignment: Text.AlignHCenter
            wrapMode: Text.WordWrap
            color: "#cccccc"
            visible: host.lastError.length > 0 || (host.sourcePath.length === 0 && !host.ipcActive)
            text: host.lastError.length > 0
                  ? "Cycle Paper error: " + host.lastError
                  : "Select a .cycl archive, pack directory, or manifest.json in Desktop and Wallpaper settings."
        }
    }
}
