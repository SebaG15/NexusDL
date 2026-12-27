import QtQuick 2.15
import QtQuick.Controls 2.15
import QtQuick.Layouts 2.15
import ".."
import "../Components"

AppDialog {
    id: settingsDialog
    objectName: "settingsDialog"
    titleText: "Ajustes"
    acceptText: "Guardar"
    cancelText: "Cancelar"
    width: 620
    height: 560

    property var appBridge: typeof AppBridge !== "undefined" ? AppBridge : null
    property string preset: "balanced"
    property int globalLimit: 0
    property string host: "127.0.0.1"
    property alias port: portBox.value
    property string hardwareSummary: ""
    property string defaultDir: ""
    property string formError: ""

    function refreshFromBridge() {
        if (!settingsDialog.appBridge) return;
        settingsDialog.preset = settingsDialog.appBridge.preset;
        settingsDialog.host = settingsDialog.appBridge.daemon_host;
        settingsDialog.port = settingsDialog.appBridge.daemon_port;
        settingsDialog.hardwareSummary = settingsDialog.appBridge.hardware_summary;
        if (typeof settingsDialog.appBridge.defaultDownloadDir === "function") {
            settingsDialog.defaultDir = settingsDialog.appBridge.defaultDownloadDir();
        }
        switch (settingsDialog.preset) {
            case "eco": presetCombo.currentIndex = 0; break;
            case "turbo": presetCombo.currentIndex = 2; break;
            default: presetCombo.currentIndex = 1; break;
        }
        settingsDialog.formError = "";
    }

    Component.onCompleted: refreshFromBridge()
    onAboutToShow: refreshFromBridge()

    acceptHandler: function() {
        if (!settingsDialog.appBridge) {
            settingsDialog.formError = "El puente de la aplicación no está disponible.";
            return;
        }
        var err = settingsDialog.appBridge.saveSettings(
            settingsDialog.host,
            settingsDialog.port,
            settingsDialog.preset,
            settingsDialog.globalLimit
        );
        if (err && err.length > 0) {
            settingsDialog.formError = err;
            return;
        }
        settingsDialog.formError = "";
        settingsDialog.accept();
    }

    Text {
        text: "Modo de rendimiento (auto-tuning por RAM y disco)"
        color: Theme.textSecondary
        font.pixelSize: Theme.fontSmall
        font.weight: Font.DemiBold
    }
    AppComboBox {
        id: presetCombo
        objectName: "presetCombo"
        Layout.fillWidth: true
        model: ["eco", "balanced", "turbo"]
        onActivated: {
            settingsDialog.preset = currentText;
            if (settingsDialog.appBridge && typeof settingsDialog.appBridge.setPreset === "function") {
                // Solo vista previa local; se aplica definitivamente al guardar.
            }
        }
    }
    Rectangle {
        Layout.fillWidth: true
        Layout.preferredHeight: hardwareLabel.implicitHeight + 14
        color: Theme.bgInput
        radius: Theme.radiusSm
        border.width: 1
        border.color: Theme.border
        Text {
            id: hardwareLabel
            objectName: "hardwareSummaryLabel"
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.verticalCenter: parent.verticalCenter
            anchors.leftMargin: 10
            anchors.rightMargin: 10
            text: "Hardware detectado: " + (settingsDialog.hardwareSummary || "detectando…")
            color: Theme.textSecondary
            font.pixelSize: Theme.fontSmall
            wrapMode: Text.Wrap
        }
    }

    Text {
        text: "Límite global de velocidad (KB/s, 0 = sin límite)"
        color: Theme.textSecondary
        font.pixelSize: Theme.fontSmall
        font.weight: Font.DemiBold
    }
    AppSpinBox {
        id: limitBox
        objectName: "limitBox"
        Layout.fillWidth: true
        from: 0
        to: 1024 * 1024
        stepSize: 256
        value: settingsDialog.globalLimit
        onValueChanged: settingsDialog.globalLimit = value
    }

    Text {
        text: "Conexión del daemon (host y puerto reales)"
        color: Theme.textSecondary
        font.pixelSize: Theme.fontSmall
        font.weight: Font.DemiBold
    }
    RowLayout {
        Layout.fillWidth: true
        spacing: Theme.space2

        AppTextField {
            id: hostField
            objectName: "hostField"
            Layout.fillWidth: true
            text: settingsDialog.host
            placeholderText: "127.0.0.1"
            onTextChanged: settingsDialog.host = text
        }
        Text {
            text: ":"
            color: Theme.textSecondary
            font.pixelSize: Theme.fontLarge
        }
        AppSpinBox {
            id: portBox
            objectName: "portField"
            Layout.preferredWidth: 132
            from: 1
            to: 65535
            stepSize: 1
            value: settingsDialog.port
        }
    }
    Text {
        objectName: "connectionSummaryLabel"
        Layout.fillWidth: true
        text: "Daemon: " + settingsDialog.host + ":" + settingsDialog.port
        color: Theme.textPrimary
        font.family: Theme.monoFont
        font.pixelSize: Theme.fontBody
    }

    Text {
        text: "Carpeta de descargas por defecto"
        color: Theme.textSecondary
        font.pixelSize: Theme.fontSmall
        font.weight: Font.DemiBold
    }
    AppTextField {
        id: defaultDirField
        objectName: "defaultDirField"
        Layout.fillWidth: true
        text: settingsDialog.defaultDir
        readOnly: true
    }

    Text {
        objectName: "settingsErrorLabel"
        Layout.fillWidth: true
        visible: settingsDialog.formError !== ""
        text: settingsDialog.formError
        color: Theme.statusError
        font.pixelSize: Theme.fontSmall
        wrapMode: Text.Wrap
    }
}
