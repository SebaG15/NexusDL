import QtQuick 2.15
import ".."

// Pastilla de estado con texto de alto contraste (nunca vacía ni invisible).
Rectangle {
    id: root

    property string status: "pending"
    property string label: ""

    readonly property string resolvedLabel: {
        if (label !== "") return label;
        switch (status) {
            case "active":
            case "downloading":
            case "pending": return "Descargando";
            case "complete":
            case "completed": return "Completado";
            case "paused": return "Pausado";
            case "expired_link": return "Expirado";
            case "error": return "Error";
            default: return "Pendiente";
        }
    }

    readonly property color statusColor: {
        switch (status) {
            case "active":
            case "downloading":
            case "pending": return Theme.statusDownloading;
            case "complete":
            case "completed": return Theme.statusCompleted;
            case "paused": return Theme.statusPaused;
            case "expired_link": return Theme.statusExpired;
            case "error": return Theme.statusError;
            default: return Theme.textSecondary;
        }
    }

    implicitWidth: badgeText.implicitWidth + 16
    implicitHeight: 22
    radius: 11
    color: Qt.rgba(statusColor.r, statusColor.g, statusColor.b, 0.16)
    border.width: 1
    border.color: Qt.rgba(statusColor.r, statusColor.g, statusColor.b, 0.45)

    Text {
        id: badgeText
        anchors.centerIn: parent
        text: root.resolvedLabel
        color: root.statusColor
        font.pixelSize: Theme.fontSmall
        font.weight: Font.DemiBold
    }
}
