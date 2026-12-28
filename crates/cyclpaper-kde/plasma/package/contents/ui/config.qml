import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Dialogs
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

Kirigami.FormLayout {
    id: root
    twinFormLayouts: parentLayout

    property alias cfg_SourcePath: sourcePathField.text
    property alias cfg_Variant: variantField.text
    property alias cfg_SocketPath: socketPathField.text
    property alias cfg_FpsCap: fpsSpinBox.value
    property alias cfg_EnableIpc: enableIpcCheck.checked
    property alias cfg_PauseOnOccluded: pauseCheck.checked
    property alias cfg_Smooth: smoothCheck.checked
    property alias formLayout: root

    RowLayout {
        Kirigami.FormData.label: "Scene / Pack:"
        Layout.fillWidth: true

        QQC2.TextField {
            id: sourcePathField
            Layout.fillWidth: true
            placeholderText: "/path/to/pack, scene.cycl, or manifest.json"
        }

        QQC2.Button {
            text: "File…"
            onClicked: fileDialog.open()
        }

        QQC2.Button {
            text: "Folder…"
            onClicked: folderDialog.open()
        }
    }

    QQC2.TextField {
        id: variantField
        Kirigami.FormData.label: "Variant:"
        placeholderText: "(optional; empty uses default / clock schedule)"
    }

    QQC2.SpinBox {
        id: fpsSpinBox
        Kirigami.FormData.label: "FPS cap:"
        from: 1
        to: 240
    }

    QQC2.CheckBox {
        id: enableIpcCheck
        Kirigami.FormData.label: "IPC control:"
        text: "Listen for cyclpaper CLI commands (apply, clock, set, status)"
    }

    QQC2.TextField {
        id: socketPathField
        Kirigami.FormData.label: "IPC socket:"
        enabled: enableIpcCheck.checked
        placeholderText: "(default: $XDG_RUNTIME_DIR/cyclpaper.sock)"
    }

    QQC2.CheckBox {
        id: pauseCheck
        Kirigami.FormData.label: "Power saving:"
        text: "Pause cycling when desktop is hidden or locked"
    }

    QQC2.CheckBox {
        id: smoothCheck
        Kirigami.FormData.label: "Scaling:"
        text: "Smooth linear filtering (unchecked = crisp pixel art)"
    }

    FileDialog {
        id: fileDialog
        title: "Select Cycle Paper archive or manifest"
        nameFilters: ["Cycle Paper files (*.cycl *.json)", "All files (*)"]
        onAccepted: sourcePathField.text = selectedFile.toString()
    }

    FolderDialog {
        id: folderDialog
        title: "Select Cycle Paper pack or scene directory"
        onAccepted: sourcePathField.text = selectedFolder.toString()
    }
}
