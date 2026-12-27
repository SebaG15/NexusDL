import QtQuick 2.15
import QtQuick.Controls 2.15
import QtQuick.Layouts 2.15
import ".."
import "../Components"

AppDialog {
    id: welcomeDialog
    objectName: "welcomeDialog"
    titleText: "Bienvenido a Aria2DM"
    acceptText: "Cerrar"
    closeOnly: true
    showCancel: false
    width: 640
    height: 600

    property var appBridge: typeof AppBridge !== "undefined" ? AppBridge : null
    property string extensionPath: ""
    property bool daemonActive: false
    property string statusNote: ""
    property string chromiumId: ""
    property string firefoxId: ""

    function refreshDiagnostics() {
        if (!welcomeDialog.appBridge) return;
        if (typeof welcomeDialog.appBridge.getExtensionPath === "function") {
            welcomeDialog.extensionPath = welcomeDialog.appBridge.getExtensionPath();
        }
        if (typeof welcomeDialog.appBridge.pingExtensionBridge === "function") {
            welcomeDialog.daemonActive = welcomeDialog.appBridge.pingExtensionBridge();
        }
        if (typeof welcomeDialog.appBridge.chromiumExtensionId === "function") {
            welcomeDialog.chromiumId = welcomeDialog.appBridge.chromiumExtensionId();
        }
        if (typeof welcomeDialog.appBridge.firefoxExtensionId === "function") {
            welcomeDialog.firefoxId = welcomeDialog.appBridge.firefoxExtensionId();
        }
    }

    function copyToClipboard(value) {
        copyHelper.text = String(value);
        copyHelper.selectAll();
        copyHelper.copy();
        welcomeDialog.statusNote = "ID copiado al portapapeles.";
    }

    Component.onCompleted: refreshDiagnostics()
    onAboutToShow: refreshDiagnostics()

    TextEdit {
        id: copyHelper
        visible: false
        width: 1
        height: 1
    }

    Text {
        text: "Todo listo para descargar sin terminal."
        font.bold: true
        font.pixelSize: Theme.fontLarge
        color: Theme.textPrimary
    }

    Rectangle {
        Layout.fillWidth: true
        height: 1
        color: Theme.border
    }

    RowLayout {
        Layout.fillWidth: true
        spacing: Theme.space2

        Rectangle {
            width: 10
            height: 10
            radius: 5
            color: welcomeDialog.daemonActive ? Theme.statusCompleted : Theme.statusPaused
        }
        Text {
            Layout.fillWidth: true
            text: welcomeDialog.daemonActive
                ? "Core Daemon activo: el puente del navegador puede enviar descargas"
                : "Daemon en espera: se inicia automáticamente al abrir la app"
            color: Theme.textPrimary
            font.pixelSize: Theme.fontBody
            wrapMode: Text.Wrap
        }
    }

    Text {
        Layout.fillWidth: true
        wrapMode: Text.Wrap
        text: "Los 7 motores incluidos (libtorrent, aria2c, yt-dlp, ffmpeg, N_m3u8DL-RE, rclone y gallery-dl) se detectan automáticamente con prioridad: usuario → incluido → sistema."
        color: Theme.textSecondary
        font.pixelSize: Theme.fontSmall
    }

    Text {
        Layout.fillWidth: true
        wrapMode: Text.Wrap
        text: "Extensión de navegador: en Chrome, Brave, Edge, Opera o Vivaldi carga la carpeta 'chromium-unpacked' (Cargar descomprimida). En Firefox, LibreWolf, Waterfox, Floorp o Zen carga 'nexusdl-ext-firefox.zip' como complemento temporal."
        color: Theme.textSecondary
        font.pixelSize: Theme.fontSmall
    }

    Rectangle {
        Layout.fillWidth: true
        Layout.preferredHeight: diagColumn.implicitHeight + 18
        color: Theme.bgInput
        radius: Theme.radiusSm
        border.width: 1
        border.color: Theme.border

        ColumnLayout {
            id: diagColumn
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.verticalCenter: parent.verticalCenter
            anchors.leftMargin: 10
            anchors.rightMargin: 10
            spacing: 4

            Text {
                Layout.fillWidth: true
                text: "Carpeta de extensión: " + (welcomeDialog.extensionPath !== "" ? welcomeDialog.extensionPath : "no encontrada")
                color: Theme.textPrimary
                font.pixelSize: Theme.fontSmall
                elide: Text.ElideMiddle
            }
            RowLayout {
                Layout.fillWidth: true
                spacing: Theme.space2
                Text {
                    Layout.fillWidth: true
                    text: "ID Chromium: " + (welcomeDialog.chromiumId !== "" ? welcomeDialog.chromiumId : "—")
                    color: Theme.textSecondary
                    font.family: Theme.monoFont
                    font.pixelSize: Theme.fontSmall
                    elide: Text.ElideMiddle
                }
                AppButton {
                    text: "Copiar ID"
                    variant: "secondary"
                    onClicked: welcomeDialog.copyToClipboard(welcomeDialog.chromiumId)
                }
            }
            Text {
                Layout.fillWidth: true
                text: "ID Firefox: " + (welcomeDialog.firefoxId !== "" ? welcomeDialog.firefoxId : "—")
                color: Theme.textSecondary
                font.family: Theme.monoFont
                font.pixelSize: Theme.fontSmall
                elide: Text.ElideMiddle
            }
        }
    }

    RowLayout {
        spacing: Theme.space2

        AppButton {
            text: "Abrir carpeta de extensión"
            variant: "secondary"
            onClicked: {
                if (welcomeDialog.appBridge && typeof welcomeDialog.appBridge.openExtensionFolder === "function") {
                    var ok = welcomeDialog.appBridge.openExtensionFolder();
                    welcomeDialog.statusNote = ok ? "Carpeta abierta." : "No se encontró la carpeta de extensión.";
                }
            }
        }
        AppButton {
            text: "Registrar navegadores"
            variant: "secondary"
            onClicked: {
                if (welcomeDialog.appBridge && typeof welcomeDialog.appBridge.installBrowserHosts === "function") {
                    welcomeDialog.appBridge.installBrowserHosts();
                    welcomeDialog.statusNote = "Manifests de Native Messaging registrados con el ID fijo.";
                }
            }
        }
    }

    Text {
        Layout.fillWidth: true
        text: welcomeDialog.statusNote
        color: Theme.statusCompleted
        font.pixelSize: Theme.fontSmall
        visible: welcomeDialog.statusNote !== ""
        wrapMode: Text.Wrap
    }
}
