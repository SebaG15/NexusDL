import QtQuick 2.15
import QtQuick.Controls 2.15
import QtQuick.Layouts 2.15
import "."

// Mapa visual ligero de segmentos + leyenda (sin Canvas pesado ni efectos GPU).
Item {
    id: segmentMap
    objectName: "segmentMap"

    property var segmentsModel: null
    property var segmentsData: []
    property var buckets: []
    property int maxBuckets: 48
    property real barHeight: 14

    implicitHeight: barHeight + 8 + 16
    height: implicitHeight

    function rebuild() {
        var list = [];
        var src = segmentMap.segmentsData;
        if (src && src.length > 0) {
            for (var i = 0; i < src.length && list.length < segmentMap.maxBuckets; i++) {
                var seg = src[i];
                var st = seg.status !== undefined ? String(seg.status) : "pending";
                if (st === "done") list.push("done");
                else if (st === "active") list.push("active");
                else list.push("pending");
            }
        }
        var count = list.length > 0 ? list.length : 24;
        if (list.length === 0) {
            for (var j = 0; j < count; j++) list.push("pending");
        }
        segmentMap.buckets = list;
    }

    onSegmentsDataChanged: rebuild()
    Component.onCompleted: rebuild()

    readonly property real barWidth: {
        var n = segmentMap.buckets.length || 1;
        return Math.max(2, (width - (n - 1) * 2) / n);
    }

    Item {
        id: barsRow
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.top: parent.top
        height: segmentMap.barHeight
        clip: true

        Repeater {
            model: segmentMap.buckets
            Rectangle {
                x: index * (segmentMap.barWidth + 2)
                y: 0
                width: segmentMap.barWidth
                height: segmentMap.barHeight
                radius: 2
                color: {
                    if (modelData === "done") return Theme.statusCompleted;
                    if (modelData === "active") return Theme.statusDownloading;
                    return Theme.border;
                }
            }
        }
    }

    RowLayout {
        anchors.left: parent.left
        anchors.bottom: parent.bottom
        spacing: 14

        Row {
            spacing: 5
            Rectangle { width: 9; height: 9; radius: 2; color: Theme.statusCompleted; anchors.verticalCenter: parent.verticalCenter }
            Text { text: "Completado"; color: Theme.textSecondary; font.pixelSize: Theme.fontSmall }
        }
        Row {
            spacing: 5
            Rectangle { width: 9; height: 9; radius: 2; color: Theme.statusDownloading; anchors.verticalCenter: parent.verticalCenter }
            Text { text: "Activo"; color: Theme.textSecondary; font.pixelSize: Theme.fontSmall }
        }
        Row {
            spacing: 5
            Rectangle { width: 9; height: 9; radius: 2; color: Theme.border; anchors.verticalCenter: parent.verticalCenter }
            Text { text: "Pendiente"; color: Theme.textSecondary; font.pixelSize: Theme.fontSmall }
        }
    }
}
