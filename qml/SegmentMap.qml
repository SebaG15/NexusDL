import QtQuick 2.15
import QtQuick.Controls 2.15
import QtQuick.Layouts 2.15

pragma Singleton

// Ligero mapa visual de segmentos estilo IDM
// Usa Canvas para renderizado optimizado, sin efectos pesados

Item {
    id: segmentMap
    
    property var segmentsModel: null  // Espera un modelo con datos de segmentos
    property real segmentHeight: 16
    property real segmentSpacing: 2
    property real maxWidth: parent.width
    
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
            
            if (!segmentsModel || segmentsModel.count === 0) return;
            
            var segmentWidth = Math.max(1, (width - (segmentsModel.count - 1) * segmentMap.segmentSpacing) / segmentsModel.count);
            var y = 0;
            
            for (var i = 0; i < segmentsModel.count; i++) {
                var item = segmentsModel.data(i, AppBridge.activeSegmentsRole);
                var color = Theme.statusDownloading;
                
                if (item && item.length > 0) {
                    if (item.every(function(s) { return s.completed; })) {
                        color = Theme.statusCompleted;
                    } else if (item.some(function(s) { return s.paused; })) {
                        color = Theme.statusPaused;
                    } else if (item.some(function(s) { return s.error; })) {
                        color = Theme.statusError;
                    }
                }
                
                ctx.fillStyle = color;
                ctx.fillRect(i * (segmentWidth + segmentMap.segmentSpacing), y, segmentWidth, segmentMap.segmentHeight);
                y += segmentMap.segmentSpacing;
            }
        }
    }
}