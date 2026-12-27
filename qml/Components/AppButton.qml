import QtQuick 2.15
import QtQuick.Controls 2.15
import ".."

Button {
    id: root

    // primary | secondary | danger | ghost
    property string variant: "secondary"
    property int hPadding: 10

    implicitHeight: 32
    implicitWidth: Math.max(44, label.implicitWidth + hPadding * 2)
    font.pixelSize: Theme.fontBody
    font.weight: Font.Medium
    focusPolicy: Qt.StrongFocus
    hoverEnabled: true

    readonly property color _fg: {
        if (!root.enabled) return Theme.textMuted;
        if (root.variant === "primary") return "#FFFFFF";
        if (root.variant === "danger") return "#FEE2E2";
        if (root.variant === "ghost") return root.hovered ? Theme.textPrimary : Theme.textSecondary;
        return Theme.textPrimary;
    }

    contentItem: Text {
        id: label
        text: root.text
        font: root.font
        color: root._fg
        horizontalAlignment: Text.AlignHCenter
        verticalAlignment: Text.AlignVCenter
        elide: Text.ElideRight
    }

    background: Rectangle {
        radius: Theme.radiusSm
        color: {
            if (!root.enabled) return "#161C28";
            if (root.variant === "primary") return root.down ? "#1D4ED8" : (root.hovered ? Theme.accentHover : Theme.accent);
            if (root.variant === "danger") return root.down ? "#7F1D1D" : (root.hovered ? "#991B1B" : "#3B1D22");
            if (root.variant === "ghost") return root.down ? Theme.selected : (root.hovered ? Theme.hover : "transparent");
            return root.down ? Theme.selected : (root.hovered ? Theme.hover : Theme.bgCard);
        }
        border.width: root.variant === "ghost" ? 0 : 1
        border.color: {
            if (!root.enabled) return "#222A38";
            if (root.variant === "primary") return Theme.accent;
            if (root.variant === "danger") return "#B91C1C";
            if (root.variant === "ghost") return "transparent";
            return root.visualFocus ? Theme.borderFocus : Theme.border;
        }
    }
}
