import QtQuick 2.15
import QtQuick.Controls 2.15
import QtQuick.Layouts 2.15
import ".."
import "../Components"

AppDialog {
    id: sidecarsDialog
    objectName: "sidecarsDialog"
    titleText: "Motores y herramientas (sidecars)"
    acceptText: "Cerrar"
    closeOnly: true
    showCancel: false
    width: 640
    height: 560

    property var appBridge: typeof AppBridge !== "undefined" ? AppBridge : null
    property var sidecars: []
    property bool loading: true
    property string updateMessage: ""

    function reload() {
        if (sidecarsDialog.appBridge && typeof sidecarsDialog.appBridge.refreshSidecars === "function") {
            sidecarsDialog.sidecars = sidecarsDialog.appBridge.refreshSidecars();
            sidecarsDialog.loading = false;
            sidecarsDialog.updateMessage = sidecarsDialog.sidecars.length + " motores revisados (incluido = dentro de la app)";
        }
    }

    function shortText(value) {
        var s = String(value);
        return s.length > 42 ? s.substring(0, 42) + "…" : s;
    }

    function originLabel(origin) {
        switch (origin) {
            case "bundled": return "incluido";
            case "user": return "usuario";
            case "system": return "sistema";
            default: return "no encontrado";
        }
    }

    Component.onCompleted: reload()
    onAboutToShow: reload()

    RowLayout {
        Layout.fillWidth: true
        spacing: Theme.space2

        AppButton {
            text: "Actualizar motores"
            variant: "secondary"
            onClicked: {
                if (sidecarsDialog.appBridge && typeof sidecarsDialog.appBridge.updateSidecar === "function") {
                    sidecarsDialog.appBridge.updateSidecar("yt-dlp");
                    sidecarsDialog.updateMessage = "Actualizando yt-dlp en segundo plano…";
                }
            }
        }
        AppButton {
            text: "Recargar"
            variant: "secondary"
            onClicked: {
                sidecarsDialog.reload();
                sidecarsDialog.updateMessage = "Lista actualizada.";
            }
        }
        Text {
            Layout.fillWidth: true
            text: sidecarsDialog.updateMessage
            color: Theme.textSecondary
            font.pixelSize: Theme.fontSmall
            elide: Text.ElideRight
        }
    }

    Rectangle {
        Layout.fillWidth: true
        Layout.preferredHeight: 430
        color: Theme.bgInput
        radius: Theme.radiusSm
        border.width: 1
        border.color: Theme.border

        ListView {
            id: sidecarsList
            objectName: "sidecarsList"
            anchors.fill: parent
            anchors.margins: 1
            clip: true
            spacing: 0
            model: sidecarsDialog.sidecars
            boundsBehavior: Flickable.StopAtBounds
            ScrollBar.vertical: ScrollBar {
                policy: ScrollBar.AlwaysOn
                contentItem: Rectangle {
                    implicitWidth: 6
                    radius: 3
                    color: Theme.border
                }
            }
            delegate: Item {
                height: 58
                width: ListView.view ? ListView.view.width : 0

                Rectangle {
                    anchors.fill: parent
                    anchors.rightMargin: 10
                    color: rowMouse.containsMouse ? Theme.hover : "transparent"
                }
                Rectangle {
                    anchors.left: parent.left
                    anchors.right: parent.right
                    anchors.rightMargin: 10
                    anchors.bottom: parent.bottom
                    height: 1
                    color: Theme.border
                    opacity: 0.6
                }

                RowLayout {
                    anchors.fill: parent
                    anchors.leftMargin: 12
                    anchors.rightMargin: 20
                    spacing: Theme.space2

                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 2

                        RowLayout {
                            spacing: Theme.space2
                            Text {
                                text: modelData.name
                                font.bold: true
                                color: Theme.textPrimary
                                font.pixelSize: Theme.fontMedium
                            }
                            Text {
                                text: "(" + sidecarsDialog.originLabel(modelData.origin) + ")"
                                color: Theme.textSecondary
                                font.pixelSize: Theme.fontSmall
                            }
                            Rectangle {
                                visible: false
                                width: 0; height: 0
                            }
                        }

                        RowLayout {
                            spacing: Theme.space2
                            Layout.fillWidth: true

                            Text {
                                objectName: "sidecarVersion_" + modelData.name
                                text: "Versión: " + sidecarsDialog.shortText(modelData.version)
                                color: modelData.status === "available" ? Theme.textSecondary : Theme.statusError
                                font.pixelSize: Theme.fontSmall
                                elide: Text.ElideRight
                                maximumLineCount: 1
                                Layout.maximumWidth: 240

                                MouseArea {
                                    id: verMouse
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    acceptedButtons: Qt.NoButton
                                }
                                ToolTip.visible: verMouse.containsMouse
                                ToolTip.delay: 300
                                ToolTip.text: modelData.version
                            }
                            Text {
                                Layout.fillWidth: true
                                text: modelData.path
                                color: Theme.textMuted
                                font.pixelSize: Theme.fontSmall
                                elide: Text.ElideMiddle
                                maximumLineCount: 1
                            }
                        }
                    }

                    StatusBadge {
                        objectName: "sidecarBadge_" + modelData.name
                        label: modelData.status === "available" ? "Activo" : "Falta"
                        status: modelData.status === "available" ? "completed" : "error"
                    }
                }

                MouseArea {
                    id: rowMouse
                    anchors.fill: parent
                    anchors.rightMargin: 10
                    hoverEnabled: true
                    acceptedButtons: Qt.NoButton
                }
            }
        }
    }

    Text {
        Layout.fillWidth: true
        visible: sidecarsDialog.loading
        text: "Revisando motores…"
        color: Theme.textSecondary
        font.pixelSize: Theme.fontSmall
    }
}
