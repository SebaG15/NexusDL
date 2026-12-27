import QtQuick 2.15
import QtQuick.Controls 2.15
import ".."

TextArea {
    id: root

    implicitHeight: 64
    leftPadding: 10
    rightPadding: 10
    topPadding: 8
    bottomPadding: 8
    wrapMode: TextEdit.Wrap
    color: Theme.textPrimary
    placeholderTextColor: Theme.textSecondary
    selectionColor: Theme.accent
    selectedTextColor: "#FFFFFF"
    font.pixelSize: Theme.fontBody
    selectByMouse: true
    background: Rectangle {
        radius: Theme.radiusSm
        color: Theme.bgInput
        border.width: 1
        border.color: root.activeFocus ? Theme.borderFocus : Theme.border
    }
}
