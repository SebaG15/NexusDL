import QtQuick 2.15
import QtQuick.Controls 2.15
import ".."

TextField {
    id: root

    implicitHeight: 34
    leftPadding: 10
    rightPadding: 10
    topPadding: 6
    bottomPadding: 6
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
