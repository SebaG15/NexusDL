import QtQuick 2.15
import QtQuick.Controls 2.15
import ".."

ComboBox {
    id: root

    implicitHeight: 34
    implicitWidth: 140
    font.pixelSize: Theme.fontBody
    hoverEnabled: true

    contentItem: Text {
        text: root.displayText
        font: root.font
        color: root.enabled ? Theme.textPrimary : Theme.textMuted
        verticalAlignment: Text.AlignVCenter
        elide: Text.ElideRight
        leftPadding: 10
        rightPadding: 24
    }

    indicator: Text {
        text: "▾"
        color: Theme.textSecondary
        font.pixelSize: Theme.fontMedium
        anchors.right: parent.right
        anchors.rightMargin: 9
        anchors.verticalCenter: parent.verticalCenter
    }

    background: Rectangle {
        radius: Theme.radiusSm
        color: root.down ? Theme.hover : Theme.bgInput
        border.width: 1
        border.color: root.activeFocus || root.popup.visible ? Theme.borderFocus : Theme.border
    }

    delegate: ItemDelegate {
        id: option
        width: root.popup.availableWidth
        height: 32
        highlighted: root.highlightedIndex === index
        hoverEnabled: true
        contentItem: Text {
            text: modelData !== undefined ? String(modelData) : ""
            color: Theme.textPrimary
            font.pixelSize: Theme.fontBody
            verticalAlignment: Text.AlignVCenter
            elide: Text.ElideRight
        }
        background: Rectangle {
            color: option.highlighted || option.hovered ? Theme.hover : "transparent"
            radius: 4
        }
    }

    popup: Popup {
        y: root.height + 4
        width: root.width
        implicitHeight: Math.min(contentItem.implicitHeight + 8, 240)
        padding: 4
        background: Rectangle {
            color: Theme.bgCard
            border.color: Theme.border
            border.width: 1
            radius: Theme.radiusSm
        }
        contentItem: ListView {
            clip: true
            implicitHeight: contentHeight
            model: root.popup.visible ? root.delegateModel : null
            currentIndex: root.highlightedIndex
            boundsBehavior: Flickable.StopAtBounds
            ScrollIndicator.vertical: ScrollIndicator { }
        }
    }
}
