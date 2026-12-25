import QtQuick 2.15
import QtQuick.Controls 2.15
import QtQuick.Layouts 2.15
import ".."

Dialog {
    id: welcomeDialog
    title: "Bienvenido a Aria2DM"
    standardButtons: Dialog.Close
    modal: true
    width: 540
    height: 380

    property var appBridge: typeof AppBridge !== "undefined" ? AppBridge : null
    property string extensionPath: appBridge && typeof appBridge.getExtensionPath === "function" ? appBridge.getExtensionPath() : ""
    property bool daemonActive: appBridge && typeof appBridge.pingExtensionBridge === "function" ? appBridge.pingExtensionBridge() : false
    property string statusNote: ""

    contentItem: ColumnLayout {
        spacing: Theme.spacingMedium

        Label {
            text: "Todo listo para descargar sin terminal."
            font.bold: true
            font.pixelSize: Theme.fontSizeMedium
            color: Theme.textPrimary
        }

        Rectangle {
            Layout.fillWidth: true
            height: 1
            color: Theme.borderLight
        }

        RowLayout {
            Layout.fillWidth: true
            spacing: Theme.spacingMedium

            Rectangle {
                width: 12
                height: 12
                radius: 6
                color: welcomeDialog.daemonActive ? Theme.statusCompleted : Theme.statusPaused
            }

            Label {
                text: welcomeDialog.daemonActive ? "Core Daemon y puente de navegador activos" : "Daemon en espera (se inicia automáticamente)"
                color: Theme.textPrimary
                font.pixelSize: Theme.fontSizeSmall
            }
        }

        Label {
            Layout.fillWidth: true
            wrapMode: Text.Wrap
            text: "Los motores incluidos (yt-dlp, aria2c, ffmpeg, rclone, etc.) se detectan automáticamente con prioridad: usuario -> incluido -> sistema."
            color: Theme.textSecondary
            font.pixelSize: Theme.fontSizeSmall
        }

        Label {
            Layout.fillWidth: true
            wrapMode: Text.Wrap
            text: "Extensión de navegador (Chrome/Brave/Edge/Opera/Vivaldi: Cargar descomprimida en 'chromium-unpacked'. Firefox/LibreWolf/Floorp/Zen: Cargar complemento temporal 'nexusdl-ext-firefox.zip')."
            color: Theme.textSecondary
            font.pixelSize: Theme.fontSizeSmall
        }

        Label {
            Layout.fillWidth: true
            elide: Text.ElideMiddle
            text: welcomeDialog.extensionPath ? ("Carpeta: " + welcomeDialog.extensionPath) : "Carpeta de extensión no encontrada"
            color: Theme.textPrimary
            font.pixelSize: Theme.fontSizeSmall
        }

        RowLayout {
            spacing: Theme.spacingMedium

            Button {
                text: "Abrir carpeta de extensión"
                onClicked: {
                    if (welcomeDialog.appBridge && typeof welcomeDialog.appBridge.openExtensionFolder === "function") {
                        var ok = welcomeDialog.appBridge.openExtensionFolder();
                        welcomeDialog.statusNote = ok ? "Carpeta abierta." : "No se encontró la carpeta de extensión.";
                    }
                }
            }

            Button {
                text: "Registrar navegadores"
                onClicked: {
                    if (welcomeDialog.appBridge && typeof welcomeDialog.appBridge.installBrowserHosts === "function") {
                        welcomeDialog.appBridge.installBrowserHosts();
                        welcomeDialog.statusNote = "Manifests de Native Messaging registrados.";
                    }
                }
            }
        }

        Label {
            text: welcomeDialog.statusNote
            color: Theme.statusCompleted
            font.pixelSize: Theme.fontSizeSmall
            visible: welcomeDialog.statusNote !== ""
        }

        Item {
            Layout.fillHeight: true
        }
    }
}
