import QtQuick 2.15
import QtQuick.Controls 2.15
import QtQuick.Layouts 2.15
import ".."

// Marco oscuro uniforme: header fijo + contenido con ScrollView (clip) + footer fijo.
// Así ningún campo puede desbordarse fuera del diálogo.
Dialog {
    id: root

    property string titleText: ""
    property string acceptText: "Aceptar"
    property string cancelText: "Cancelar"
    property bool showAccept: true
    property bool showCancel: true
    property bool closeOnly: false
    property var acceptHandler: null

    default property alias bodyContent: contentColumn.data

    width: 620
    height: 560
    modal: true
    closePolicy: Popup.CloseOnEscape
    anchors.centerIn: Overlay.overlay
    padding: 0
    topPadding: 0
    bottomPadding: 0
    leftPadding: 0
    rightPadding: 0

    Overlay.modal: Rectangle {
        color: "#99000000"
    }

    background: Rectangle {
        color: Theme.bgCard
        radius: Theme.radiusLg
        border.color: Theme.border
        border.width: 1
    }

    header: Item {
        height: 52
        Rectangle {
            anchors.fill: parent
            color: Theme.bgCard
            radius: Theme.radiusLg
            Rectangle {
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.bottom: parent.bottom
                height: Theme.radiusLg
                color: Theme.bgCard
            }
        }
        Text {
            anchors.left: parent.left
            anchors.leftMargin: 20
            anchors.right: parent.right
            anchors.rightMargin: 20
            anchors.verticalCenter: parent.verticalCenter
            text: root.titleText
            color: Theme.textPrimary
            font.pixelSize: Theme.fontLarge
            font.weight: Font.DemiBold
            elide: Text.ElideRight
        }
        Rectangle {
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.bottom: parent.bottom
            height: 1
            color: Theme.border
        }
    }

    contentItem: ScrollView {
        id: scroll
        clip: true
        contentWidth: availableWidth
        ScrollBar.vertical.policy: ScrollBar.AsNeeded

        ColumnLayout {
            id: contentColumn
            width: scroll.availableWidth
            spacing: Theme.space2
            anchors.left: parent.left
            anchors.leftMargin: 20
            anchors.right: parent.right
            anchors.rightMargin: 20
        }
    }

    footer: Item {
        height: 56
        Rectangle {
            anchors.fill: parent
            color: Theme.bgCard
            Rectangle {
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.top: parent.top
                height: 1
                color: Theme.border
            }
        }
        RowLayout {
            anchors.fill: parent
            anchors.leftMargin: 20
            anchors.rightMargin: 20
            spacing: Theme.space2

            Item { Layout.fillWidth: true }

            AppButton {
                id: cancelButton
                visible: root.showCancel && !root.closeOnly
                text: root.cancelText
                variant: "secondary"
                onClicked: root.reject()
            }
            AppButton {
                id: acceptButton
                visible: root.showAccept || root.closeOnly
                text: root.closeOnly ? root.acceptText : root.acceptText
                variant: "primary"
                onClicked: {
                    if (root.closeOnly) {
                        root.close();
                        return;
                    }
                    if (root.acceptHandler !== null && typeof root.acceptHandler === "function") {
                        root.acceptHandler();
                    } else {
                        root.accept();
                    }
                }
            }
        }
    }
}
