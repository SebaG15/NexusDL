import QtQuick 2.15
import QtQuick.Controls 2.15
import ".."

SpinBox {
    id: root

    implicitHeight: 34
    implicitWidth: 140
    font.pixelSize: Theme.fontBody
    editable: true

    contentItem: TextInput {
        text: root.displayText
        font: root.font
        color: root.enabled ? Theme.textPrimary : Theme.textMuted
        selectionColor: Theme.accent
        selectedTextColor: "#FFFFFF"
        horizontalAlignment: Qt.AlignLeft
        verticalAlignment: Qt.AlignVCenter
        leftPadding: 10
        rightPadding: 26
        readOnly: !root.editable
        validator: root.validator
        inputMethodHints: Qt.ImhFormattedNumbersOnly
        selectByMouse: true
    }

    up.indicator: Rectangle {
        x: root.width - 22
        y: 1
        width: 21
        height: root.height / 2 - 1
        radius: 4
        color: root.up.pressed ? Theme.selected : (root.up.hovered ? Theme.hover : "transparent")
        Text {
            anchors.centerIn: parent
            text: "▴"
            font.pixelSize: 10
            color: root.up.hovered ? Theme.textPrimary : Theme.textSecondary
        }
    }

    down.indicator: Rectangle {
        x: root.width - 22
        y: root.height / 2
        width: 21
        height: root.height / 2 - 1
        radius: 4
        color: root.down.pressed ? Theme.selected : (root.down.hovered ? Theme.hover : "transparent")
        Text {
            anchors.centerIn: parent
            text: "▾"
            font.pixelSize: 10
            color: root.down.hovered ? Theme.textPrimary : Theme.textSecondary
        }
    }

    background: Rectangle {
        radius: Theme.radiusSm
        color: Theme.bgInput
        border.width: 1
        border.color: root.activeFocus ? Theme.borderFocus : Theme.border
    }
}
