import QtQuick 2.15
import QtQuick.Controls 2.15
import QtQuick.Layouts 2.15

import Aria2DM 1.0

Item {
    id: mainWindow
    
    // Ancho/altura por defecto para la ventana principal
    implicitWidth: 800
    implicitHeight: 600
    
    // Fondo principal
    Rectangle {
        anchors.fill: parent
        color: Theme.backgroundMain
    }

    // Barra superior compacta
    Rectangle {
        id: topBar
        anchors.top: parent.top
        anchors.left: parent.left
        anchors.right: parent.right
        height: 48
        color: Theme.backgroundSecondary
        border.color: Theme.borderMedium
        border.width: 0
        
        RowLayout {
            anchors.fill: parent
            spacing: Theme.spacingMedium
            padding: Theme.spacingMedium
            
            // Botón Añadir descarga
            Button {
                id: addButton
                text: "+ Añadir"
                implicitWidth: 80
                implicitHeight: 32
                palette.button: Theme.accentPrimary
                palette.buttonText: Theme.textPrimary
                onClicked: {
                    var dialog = AddDownloadDialog.createDialog(mainWindow);
                    dialog.open();
                }
            }
            
            // Controles de preset
            ComboBox {
                id: presetCombo
                implicitWidth: 100
                model: ["eco", "balanced", "turbo"]
                currentIndex: {
                    switch (AppBridge.preset) {
                        case "eco": return 0;
                        case "balanced": return 1;
                        case "turbo": return 2;
                        default: return 1;
                    }
                }
                onCurrentIndexChanged: {
                    AppBridge.setPreset(modelData);
                }
            }
            
            // Botones de acción
            Button {
                id: pauseButton
                text: AppBridge.global_speed > 0 ? "Pausar" : "Reanudar"
                implicitWidth: 80
                implicitHeight: 32
                enabled: AppBridge.active_segments.length > 0
                onClicked: {
                    if (AppBridge.global_speed > 0) {
                        AppBridge.setGlobalSpeedLimit(0);
                    } else {
                        AppBridge.setGlobalSpeedLimit(1024 * 1024);
                    }
                }
            }
            
            Button {
                id: cancelButton
                text: "Cancelar"
                implicitWidth: 80
                implicitHeight: 32
                enabled: AppBridge.active_segments.length > 0
                onClicked: {
                    // Implementar en Hito 4.3
                    console.log("Cancelar no implementado aún");
                }
            }
            
            Item {
                Layout.fillWidth: true
            }
            
            // Indicador conexión/velocidad
            Label {
                id: connectionLabel
                text: AppBridge.connected ? "Conectado" : "Desconectado"
                color: AppBridge.connected ? Theme.statusCompleted : Theme.statusError
                font.pixelSize: Theme.fontSizeSmall
            }
        }
    }
    
    // Sidebar de categorías
    Rectangle {
        id: sidebar
        anchors.top: topBar.bottom
        anchors.bottom: parent.bottom
        anchors.left: parent.left
        width: 140
        color: Theme.backgroundSecondary
        border.color: Theme.borderMedium
        border.width: 1
        
        ColumnLayout {
            anchors.fill: parent
            spacing: Theme.spacingSmall
            padding: Theme.spacingMedium
            
            Repeater {
                model: [
                    {text: "Todas", value: "Todas"},
                    {text: "Descargando", value: "downloading"},
                    {text: "Completadas", value: "completed"},
                    {text: "Pausadas", value: "paused"},
                    {text: "Errores", value: "error"}
                ]
            }
        }
    }
    
    // Lista principal virtualizada
    ListView {
        id: taskListView
        anchors.top: topBar.bottom
        anchors.bottom: segmentMap.top
        anchors.left: sidebar.right
        anchors.right: parent.right
        anchors.topMargin: Theme.spacingMedium
        anchors.bottomMargin: Theme.spacingMedium
        anchors.leftMargin: Theme.spacingMedium
        anchors.rightMargin: Theme.spacingMedium
        
        model: TaskListModel
        delegate: Item {
            height: 60
            
            Rectangle {
                anchors.fill: parent
                color: Theme.backgroundSecondary
                radius: 4
                border.color: Theme.borderLight
                border.width: 1
                
                RowLayout {
                    anchors.fill: parent
                    spacing: Theme.spacingMedium
                    padding: Theme.spacingMedium
                    
                    // Icono de estado
                    Rectangle {
                        width: 32
                        height: 32
                        color: {
                            var status = modelData.status;
                            if (status === "downloading") return Theme.statusDownloading;
                            if (status === "completed") return Theme.statusCompleted;
                            if (status === "paused") return Theme.statusPaused;
                            if (status === "error") return Theme.statusError;
                            return Theme.textSecondary;
                        }
                        radius: 4
                    }
                    
                    // Info tarea
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: Theme.spacingSmall
                        
                        Label {
                            text: modelData.filename
                            color: Theme.textPrimary
                            font.pixelSize: Theme.fontSizeMedium
                            elide: Text.ElideRight
                            maximumLineCount: 1
                        }
                        Label {
                            text: modelData.url
                            color: Theme.textSecondary
                            font.pixelSize: Theme.fontSizeSmall
                            elide: Text.ElideRight
                            maximumLineCount: 1
                        }
                        Label {
                            text: "%1 - %2".replace("%1", modelData.progress).replace("%2", modelData.speed)
                            color: Theme.textSecondary
                            font.pixelSize: Theme.fontSizeSmall
                        }
                    }
                    
                    // Barra de progreso
                    Rectangle {
                        width: 120
                        height: 4
                        color: Theme.borderLight
                        
                        Rectangle {
                            anchors.top: parent.top
                            anchors.left: parent.left
                            width: Math.max(0, modelData.progress * parent.width)
                            height: parent.height
                            color: Theme.accentPrimary
                        }
                    }
                }
            }
        }
    }
    
    // Mapa de segmentos inferior
    SegmentMap {
        id: segmentMap
        anchors.bottom: parent.bottom
        anchors.left: sidebar.right
        anchors.right: parent.right
        anchors.bottomMargin: Theme.spacingMedium
        anchors.leftMargin: Theme.spacingMedium
        anchors.rightMargin: Theme.spacingMedium
        
        segmentsModel: TaskListModel
    }
    
    // Barra inferior con sidecars y ajustes
    Rectangle {
        id: bottomBar
        anchors.bottom: parent.bottom
        anchors.left: parent.left
        anchors.right: parent.right
        height: 44
        color: Theme.backgroundSecondary
        border.color: Theme.borderMedium
        border.width: 1
        
        RowLayout {
            anchors.fill: parent
            spacing: Theme.spacingMedium
            padding: Theme.spacingMedium
            
            Button {
                id: sidecarsButton
                text: "Sidecars"
                implicitWidth: 80
                implicitHeight: 32
                onClicked: {
                    var dialog = SidecarsDialog.createDialog(mainWindow);
                    dialog.open();
                }
            }
            
            Button {
                id: settingsButton
                text: "Ajustes"
                implicitWidth: 80
                implicitHeight: 32
                onClicked: {
                    var dialog = SettingsDialog.createDialog(mainWindow);
                    dialog.open();
                }
            }
            
            Item {
                Layout.fillWidth: true
            }
        }
    }
}