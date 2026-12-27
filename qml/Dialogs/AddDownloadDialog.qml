import QtQuick 2.15
import QtQuick.Controls 2.15
import QtQuick.Layouts 2.15
import ".."
import "../Components"

AppDialog {
    id: addDialog
    objectName: "addDownloadDialog"
    titleText: "Añadir descarga"
    acceptText: "Descargar"
    cancelText: "Cancelar"
    width: 640
    height: 600

    property var appBridge: typeof AppBridge !== "undefined" ? AppBridge : null

    property alias url: urlField.text
    property alias filename: filenameField.text
    property alias destDir: destDirField.text
    property alias mirrors: mirrorsField.text
    property alias speedLimit: speedBox.value
    property string engine: "Automático (Recomendado)"
    property var autoInfo: ({ label: "", reason: "", error: "", chain: [], engine: null, transport: null })
    property string formError: ""
    property string destError: ""

    function emptyInfo() {
        return { label: "", reason: "", error: "", chain: [], engine: null, transport: null };
    }

    function runPreview() {
        var u = addDialog.url.trim();
        if (u.length < 4 || !addDialog.appBridge || typeof addDialog.appBridge.explainUrl !== "function") {
            addDialog.autoInfo = addDialog.emptyInfo();
            return;
        }
        var info = addDialog.appBridge.explainUrl(u);
        addDialog.autoInfo = info ? info : addDialog.emptyInfo();
    }

    function refreshDestValidation() {
        if (!addDialog.appBridge || typeof addDialog.appBridge.validateDestDir !== "function") {
            addDialog.destError = "";
            return;
        }
        addDialog.destError = addDialog.destDir.trim() === "" ? "Indica la carpeta de destino." : addDialog.appBridge.validateDestDir(addDialog.destDir);
    }

    function resetForOpen() {
        addDialog.formError = "";
        addDialog.autoInfo = addDialog.emptyInfo();
        if (addDialog.destDir.trim() === "" && addDialog.appBridge && typeof addDialog.appBridge.defaultDownloadDir === "function") {
            addDialog.destDir = addDialog.appBridge.defaultDownloadDir();
        }
        addDialog.refreshDestValidation();
        addDialog.runPreview();
    }

    Component.onCompleted: resetForOpen()
    onAboutToShow: resetForOpen()

    acceptHandler: function() {
        var u = addDialog.url.trim();
        if (u.length === 0) {
            addDialog.formError = "Pega una URL para descargar.";
            return;
        }
        if (!addDialog.appBridge) {
            addDialog.formError = "El puente de la aplicación no está disponible.";
            return;
        }
        var dirErr = addDialog.appBridge.validateDestDir(addDialog.destDir);
        if (dirErr.length > 0) {
            addDialog.formError = dirErr;
            return;
        }
        var chosen = addDialog.engine === "Automático (Recomendado)" ? "" : addDialog.engine;
        var err = addDialog.appBridge.addDownload(u, addDialog.filename, addDialog.destDir, chosen, addDialog.mirrors, addDialog.speedLimit);
        if (err && err.length > 0) {
            addDialog.formError = err;
            return;
        }
        addDialog.formError = "";
        addDialog.accept();
    }

    Timer {
        id: previewTimer
        interval: 400
        repeat: false
        onTriggered: addDialog.runPreview()
    }

    // --- URL ---
    Text {
        text: "URL"
        color: Theme.textSecondary
        font.pixelSize: Theme.fontSmall
        font.weight: Font.DemiBold
    }
    AppTextField {
        id: urlField
        objectName: "urlField"
        Layout.fillWidth: true
        placeholderText: "Pega una URL (http, magnet, ftp, rclone…) o arrastra un enlace"
        onTextChanged: {
            addDialog.formError = "";
            previewTimer.restart();
        }
    }

    // --- Previsualización automática ---
    Rectangle {
        Layout.fillWidth: true
        Layout.preferredHeight: autoColumn.implicitHeight + 16
        color: {
            if (addDialog.autoInfo.error) return "#2A1518";
            if (addDialog.autoInfo.label) return Theme.selected;
            return Theme.bgInput;
        }
        radius: Theme.radiusSm
        border.width: 1
        border.color: addDialog.autoInfo.error ? Theme.statusError : Theme.border

        ColumnLayout {
            id: autoColumn
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.verticalCenter: parent.verticalCenter
            anchors.leftMargin: 10
            anchors.rightMargin: 10
            spacing: 2

            Text {
                objectName: "autoMotorLabel"
                Layout.fillWidth: true
                text: {
                    if (addDialog.autoInfo.error) return "⚠ " + addDialog.autoInfo.error;
                    if (addDialog.autoInfo.label) return "⚡ Automático: " + addDialog.autoInfo.label;
                    return "⚡ Automático: pega una URL para detectar el motor";
                }
                color: addDialog.autoInfo.error ? Theme.statusError : (addDialog.autoInfo.label ? Theme.textPrimary : Theme.textMuted)
                font.pixelSize: Theme.fontBody
                font.weight: Font.DemiBold
                wrapMode: Text.Wrap
            }
            Text {
                objectName: "autoReasonLabel"
                Layout.fillWidth: true
                visible: text !== ""
                text: {
                    if (addDialog.autoInfo.error) return "";
                    if (!addDialog.autoInfo.label) return "Modo Inteligente: elige el mejor motor por ti.";
                    var parts = [];
                    if (addDialog.autoInfo.reason) parts.push(String(addDialog.autoInfo.reason));
                    if (addDialog.autoInfo.chain && addDialog.autoInfo.chain.length > 0) parts.push("Cadena: " + addDialog.autoInfo.chain.join(" → "));
                    return parts.join(" · ");
                }
                color: Theme.textSecondary
                font.pixelSize: Theme.fontSmall
                wrapMode: Text.Wrap
            }
        }
    }

    // --- Carpeta destino ---
    Text {
        text: "Carpeta destino"
        color: Theme.textSecondary
        font.pixelSize: Theme.fontSmall
        font.weight: Font.DemiBold
    }
    AppTextField {
        id: destDirField
        objectName: "destDirField"
        Layout.fillWidth: true
        placeholderText: "Carpeta real de descargas del usuario"
        onTextChanged: {
            destTimer.restart();
        }
    }
    Text {
        objectName: "destErrorLabel"
        Layout.fillWidth: true
        visible: addDialog.destError !== ""
        text: addDialog.destError
        color: Theme.statusError
        font.pixelSize: Theme.fontSmall
        wrapMode: Text.Wrap
    }

    Timer {
        id: destTimer
        interval: 250
        repeat: false
        onTriggered: addDialog.refreshDestValidation()
    }

    // --- Nombre + Motor ---
    RowLayout {
        Layout.fillWidth: true
        spacing: Theme.space3

        ColumnLayout {
            Layout.fillWidth: true
            spacing: 4
            Text {
                text: "Nombre (opcional)"
                color: Theme.textSecondary
                font.pixelSize: Theme.fontSmall
                font.weight: Font.DemiBold
            }
            AppTextField {
                id: filenameField
                objectName: "filenameField"
                Layout.fillWidth: true
                placeholderText: "Nombre de archivo (se detecta solo si se deja vacío)"
            }
        }

        ColumnLayout {
            Layout.preferredWidth: 220
            spacing: 4
            Text {
                text: "Motor"
                color: Theme.textSecondary
                font.pixelSize: Theme.fontSmall
                font.weight: Font.DemiBold
            }
            AppComboBox {
                id: engineCombo
                objectName: "engineCombo"
                Layout.fillWidth: true
                model: ["Automático (Recomendado)", "native_http", "aria2c", "m3u8", "yt_dlp", "gallery-dl", "rclone", "libtorrent"]
                onActivated: addDialog.engine = currentText
            }
        }
    }

    // --- Opciones avanzadas ---
    Text {
        text: "Mirrors (opcional, uno por línea)"
        color: Theme.textSecondary
        font.pixelSize: Theme.fontSmall
        font.weight: Font.DemiBold
    }
    AppTextArea {
        id: mirrorsField
        objectName: "mirrorsField"
        Layout.fillWidth: true
        Layout.preferredHeight: 56
        placeholderText: "https://espejo1.example/archivo.bin\nhttps://espejo2.example/archivo.bin"
    }

    RowLayout {
        Layout.fillWidth: true
        spacing: Theme.space3
        Text {
            text: "Límite de velocidad (KB/s, 0 = sin límite)"
            color: Theme.textSecondary
            font.pixelSize: Theme.fontSmall
            font.weight: Font.DemiBold
            Layout.fillWidth: true
        }
        AppSpinBox {
            id: speedBox
            objectName: "speedBox"
            Layout.preferredWidth: 150
            from: 0
            to: 1024 * 1024
            stepSize: 256
            value: 0
        }
    }

    Text {
        objectName: "formErrorLabel"
        Layout.fillWidth: true
        visible: addDialog.formError !== ""
        text: addDialog.formError
        color: Theme.statusError
        font.pixelSize: Theme.fontSmall
        wrapMode: Text.Wrap
    }
}
