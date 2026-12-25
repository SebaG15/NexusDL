import QtQuick 2.15
import QtQuick.Controls 2.15
import QtQuick.Layouts 2.15
import ".."

Dialog {
    id: sidecarsDialog
    title: "Sidecars"
    standardButtons: Dialog.Close
    modal: true
    width: 520
    height: 340

    property var appBridge: typeof AppBridge !== "undefined" ? AppBridge : null
    property var sidecars: [
        {name: "aria2c", status: "available", origin: "bundled", version: "N/A", path: "bundled", warnings: []},
        {name: "yt-dlp", status: "available", origin: "bundled", version: "N/A", path: "bundled", warnings: []},
        {name: "ffmpeg", status: "available", origin: "bundled", version: "N/A", path: "bundled", warnings: []},
        {name: "rclone", status: "available", origin: "bundled", version: "N/A", path: "bundled", warnings: []}
    ]
    property string updateMessage: ""

    contentItem: ColumnLayout {
        spacing: Theme.spacingMedium

        RowLayout {
            Layout.fillWidth: true
            spacing: Theme.spacingMedium

            Button {
                text: "Actualizar motores"
                onClicked: {
                    if (sidecarsDialog.appBridge && typeof sidecarsDialog.appBridge.updateSidecar === "function") {
                        sidecarsDialog.appBridge.updateSidecar("yt-dlp");
                        sidecarsDialog.updateMessage = "Actualizando yt-dlp en carpeta de usuario...";
                    }
                }
            }

            Button {
                text: "Recargar"
                onClicked: {
                    if (sidecarsDialog.appBridge && typeof sidecarsDialog.appBridge.refreshSidecars === "function") {
                        sidecarsDialog.sidecars = sidecarsDialog.appBridge.refreshSidecars();
                        sidecarsDialog.updateMessage = "Lista actualizada.";
                    }
                }
            }

            Label {
                text: sidecarsDialog.updateMessage
                color: Theme.textSecondary
                font.pixelSize: Theme.fontSizeSmall
                Layout.fillWidth: true
                elide: Text.ElideRight
            }
        }

        ListView {
            id: sidecarsList
            Layout.fillWidth: true
            Layout.fillHeight: true
            clip: true
            model: sidecarsDialog.sidecars
            delegate: Item {
                height: 64
                width: ListView.view ? ListView.view.width : 0

                Rectangle {
                    anchors.fill: parent
                    color: Theme.backgroundSecondary
                    radius: 4
                    border.color: Theme.borderLight
                    border.width: 1

                    ColumnLayout {
                        anchors.fill: parent
                        anchors.margins: Theme.spacingMedium
                        spacing: Theme.spacingSmall

                        RowLayout {
                            spacing: Theme.spacingMedium
                            Layout.fillWidth: true

                            Label {
                                text: modelData.name
                                font.bold: true
                                color: Theme.textPrimary
                                font.pixelSize: Theme.fontSizeMedium
                            }
                            Label {
                                text: modelData.origin ? ("[" + modelData.origin + "]") : ""
                                color: Theme.textSecondary
                                font.pixelSize: Theme.fontSizeSmall
                            }
                            Item {
                                Layout.fillWidth: true
                            }
                            Rectangle {
                                width: 72
                                height: 18
                                color: {
                                    switch (modelData.status) {
                                        case "running": return Theme.statusDownloading;
                                        case "completed": return Theme.statusCompleted;
                                        case "available": return Theme.statusCompleted;
                                        case "stopped": return Theme.borderMedium;
                                        default: return Theme.statusError;
                                    }
                                }
                                radius: 4
                            }
                        }

                        RowLayout {
                            spacing: Theme.spacingMedium
                            Layout.fillWidth: true

                            Label {
                                text: "Versión: " + modelData.version
                                color: Theme.textSecondary
                                font.pixelSize: Theme.fontSizeSmall
                            }
                            Label {
                                text: modelData.path
                                color: Theme.textSecondary
                                font.pixelSize: Theme.fontSizeSmall
                                elide: Text.ElideRight
                                maximumLineCount: 1
                                Layout.fillWidth: true
                            }
                        }
                    }
                }
            }
        }
    }
}