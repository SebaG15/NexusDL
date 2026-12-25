import QtQuick 2.15
import QtQuick.Controls 2.15
import QtQuick.Layouts 2.15
import "."

// Ligero mapa visual de segmentos estilo IDM
// Usa Canvas para renderizado optimizado, sin efectos pesados

Item {
    id: segmentMap
    objectName: "segmentMap"

    property var segmentsModel: null  // Espera un modelo con datos de segmentos
    property real segmentHeight: 16
    property real segmentSpacing: 2
    property real maxWidth: parent ? parent.width : 0

    implicitHeight: segmentHeight + segmentSpacing
    height: implicitHeight

    Canvas {
        id: canvas
        anchors.fill: parent
        width: segmentMap.maxWidth
        height: segmentMap.implicitHeight

        onPaint: {
            var ctx = getContext("2d");
            ctx.clearRect(0, 0, width, height);

            var count = 0;
            if (segmentsModel) {
                if (typeof segmentsModel.rowCount === "function") {
                    count = segmentsModel.rowCount();
                } else if (typeof segmentsModel.count === "number") {
                    count = segmentsModel.count;
                }
            }
            if (count === 0) return;

            var segmentWidth = Math.max(1, (width - (count - 1) * segmentMap.segmentSpacing) / count);
            var y = 0;

            for (var i = 0; i < count; i++) {
                var color = Theme.statusDownloading;
                ctx.fillStyle = color;
                ctx.fillRect(i * (segmentWidth + segmentMap.segmentSpacing), y, segmentWidth, segmentMap.segmentHeight);
                y += segmentMap.segmentSpacing;
            }
        }
    }
}