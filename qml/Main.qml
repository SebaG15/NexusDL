import QtQuick 2.15
import QtQuick.Controls 2.15
import QtQuick.Layouts 2.15
import QtQuick.Window 2.15
import "."
import "Dialogs"

ApplicationWindow {
    id: mainWindow

    // Ventana real y visible (raíz QQuickWindow)
    visible: true
    width: 800
    height: 600
    title: "Aria2DM"

    // Referencias expuestas para integración y pruebas
    property var appBridge: typeof AppBridge !== "undefined" ? AppBridge : null
    property var taskModel: typeof TaskListModel !== "undefined" ? TaskListModel : null
    property alias addDownloadDialog: addDownloadDialogItem
    property alias refreshLinkDialog: refreshLinkDialogItem
    property alias settingsDialog: settingsDialogItem
    property alias sidecarsDialog: sidecarsDialogItem
    property alias welcomeDialog: welcomeDialogItem

    // Diálogos reutilizables
    AddDownloadDialog { id: addDownloadDialogItem; objectName: "addDownloadDialog" }
    RefreshLinkDialog { id: refreshLinkDialogItem; objectName: "refreshLinkDialog" }
    SettingsDialog { id: settingsDialogItem; objectName: "settingsDialog" }
    SidecarsDialog { id: sidecarsDialogItem; objectName: "sidecarsDialog" }
    WelcomeDialog { id: welcomeDialogItem; objectName: "welcomeDialog" }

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
            anchors.margins: Theme.spacingMedium
            spacing: Theme.spacingMedium

            // Botón Añadir descarga
            Button {
                id: addButton
                text: "+ Añadir"
                implicitWidth: 80
                implicitHeight: 32
                palette.button: Theme.accentPrimary
                palette.buttonText: Theme.textPrimary
                onClicked: addDownloadDialogItem.open()
            }

            // Controles de preset
            ComboBox {
                id: presetCombo
                implicitWidth: 100
                model: ["eco", "balanced", "turbo"]
                currentIndex: {
                    if (!mainWindow.appBridge) return 1;
                    switch (mainWindow.appBridge.preset) {
                        case "eco": return 0;
                        case "balanced": return 1;
                        case "turbo": return 2;
                        default: return 1;
                    }
                }
                onActivated: {
                    if (mainWindow.appBridge && typeof mainWindow.appBridge.setPreset === "function") {
                        mainWindow.appBridge.setPreset(currentText);
                    }
                }
            }

            // Botones de acción
            Button {
                id: pauseButton
                text: (mainWindow.appBridge && mainWindow.appBridge.global_speed > 0) ? "Pausar" : "Reanudar"
                implicitWidth: 80
                implicitHeight: 32
                enabled: mainWindow.appBridge && mainWindow.appBridge.active_segments ? mainWindow.appBridge.active_segments.length > 0 : false
                onClicked: {
                    if (!mainWindow.appBridge) return;
                    if (mainWindow.appBridge.global_speed > 0) {
                        mainWindow.appBridge.setGlobalSpeedLimit(0);
                    } else {
                        mainWindow.appBridge.setGlobalSpeedLimit(1024 * 1024);
                    }
                }
            }

            Button {
                id: cancelButton
                text: "Cancelar"
                implicitWidth: 80
                implicitHeight: 32
                enabled: mainWindow.appBridge && mainWindow.appBridge.active_segments ? mainWindow.appBridge.active_segments.length > 0 : false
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
                text: (mainWindow.appBridge && mainWindow.appBridge.connected) ? "Conectado" : "Desconectado"
                color: (mainWindow.appBridge && mainWindow.appBridge.connected) ? Theme.statusCompleted : Theme.statusError
                font.pixelSize: Theme.fontSizeSmall
            }
        }
    }

    // Sidebar de categorías
    Rectangle {
        id: sidebar
        anchors.top: topBar.bottom
        anchors.bottom: bottomBar.top
        anchors.left: parent.left
        width: 140
        color: Theme.backgroundSecondary
        border.color: Theme.borderMedium
        border.width: 1

        ColumnLayout {
            anchors.fill: parent
            anchors.margins: Theme.spacingMedium
            spacing: Theme.spacingSmall

            Repeater {
                model: [
                    {text: "Todas", value: "Todas"},
                    {text: "Descargando", value: "downloading"},
                    {text: "Completadas", value: "completed"},
                    {text: "Pausadas", value: "paused"},
                    {text: "Errores", value: "error"}
                ]
                delegate: Button {
                    Layout.fillWidth: true
                    text: modelData.text
                    flat: true
                    onClicked: {
                        if (mainWindow.appBridge) {
                            console.log("Filtro seleccionado:", modelData.value);
                        }
                    }
                }
            }

            Item {
                Layout.fillHeight: true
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

        model: mainWindow.taskModel
        delegate: Item {
            width: ListView.view ? ListView.view.width : 0
            height: 60

            Rectangle {
                anchors.fill: parent
                color: Theme.backgroundSecondary
                radius: 4
                border.color: Theme.borderLight
                border.width: 1

                RowLayout {
                    anchors.fill: parent
                    anchors.margins: Theme.spacingMedium
                    spacing: Theme.spacingMedium

                    // Icono de estado
                    Rectangle {
                        width: 32
                        height: 32
                        color: {
                            var s = typeof status !== "undefined" ? status : "";
                            if (s === "downloading") return Theme.statusDownloading;
                            if (s === "completed") return Theme.statusCompleted;
                            if (s === "paused") return Theme.statusPaused;
                            if (s === "error") return Theme.statusError;
                            return Theme.textSecondary;
                        }
                        radius: 4
                    }

                    // Info tarea
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: Theme.spacingSmall

                        Label {
                            text: typeof filename !== "undefined" ? filename : ""
                            color: Theme.textPrimary
                            font.pixelSize: Theme.fontSizeMedium
                            elide: Text.ElideRight
                            maximumLineCount: 1
                        }
                        Label {
                            text: typeof url !== "undefined" ? url : ""
                            color: Theme.textSecondary
                            font.pixelSize: Theme.fontSizeSmall
                            elide: Text.ElideRight
                            maximumLineCount: 1
                        }
                        Label {
                            text: (typeof progress !== "undefined" ? progress : 0) + " - " + (typeof speedBps !== "undefined" ? speedBps : 0)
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
                            width: Math.max(0, (typeof progress !== "undefined" ? progress : 0) * parent.width)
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
        anchors.bottom: bottomBar.top
        anchors.left: sidebar.right
        anchors.right: parent.right
        anchors.bottomMargin: Theme.spacingMedium
        anchors.leftMargin: Theme.spacingMedium
        anchors.rightMargin: Theme.spacingMedium

        segmentsModel: mainWindow.taskModel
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
            anchors.margins: Theme.spacingMedium
            spacing: Theme.spacingMedium

            Button {
                id: sidecarsButton
                text: "Sidecars"
                implicitWidth: 80
                implicitHeight: 32
                onClicked: sidecarsDialogItem.open()
            }

            Button {
                id: settingsButton
                text: "Ajustes"
                implicitWidth: 80
                implicitHeight: 32
                onClicked: settingsDialogItem.open()
            }

            Button {
                id: welcomeButton
                text: "Asistente"
                implicitWidth: 88
                implicitHeight: 32
                onClicked: welcomeDialogItem.open()
            }

            Item {
                Layout.fillWidth: true
            }
        }
    }
}