import QtQuick 2.15
import QtQuick.Controls 2.15
import QtQuick.Layouts 2.15
import ".."

Dialog {
    id: settingsDialog
    title: "Ajustes"
    standardButtons: Dialog.Ok | Dialog.Cancel
    modal: true
    width: 400
    height: 200
    
    property string preset: (typeof AppBridge !== "undefined" && AppBridge && AppBridge.preset !== undefined && AppBridge.preset !== null && String(AppBridge.preset) !== "") ? String(AppBridge.preset) : "balanced"
    property int globalLimit: 0
    property string host: ""
    property int port: 8080
    
    contentItem: Item {
        anchors.fill: parent
        
        ColumnLayout {
            anchors.fill: parent
            anchors.margins: Theme.spacingMedium
            spacing: Theme.spacingMedium
            
            // Preset
            Label {
                text: "Modo:"
                font.pixelSize: Theme.fontSizeSmall
            }
            ComboBox {
                id: presetCombo
                model: ["eco", "balanced", "turbo"]
                currentIndex: {
                    switch(settingsDialog.preset) {
                        case "eco": return 0;
                        case "balanced": return 1;
                        case "turbo": return 2;
                        default: return 1;
                    }
                }
                onActivated: settingsDialog.preset = currentText
                Layout.fillWidth: true
            }
            
            // Límite global
            Label {
                text: "Límite global (KB/s):"
                font.pixelSize: Theme.fontSizeSmall
            }
            SpinBox {
                id: limitBox
                value: settingsDialog.globalLimit
                onValueChanged: settingsDialog.globalLimit = value
                from: 0
                to: 1024 * 1024
                stepSize: 1024
                Layout.fillWidth: true
            }
            
            // Conexión
            Label {
                text: "Host/Puerto:"
                font.pixelSize: Theme.fontSizeSmall
            }
            RowLayout {
                spacing: Theme.spacingMedium
                Layout.fillWidth: true
                
                TextField {
                    id: hostField
                    text: settingsDialog.host
                    onTextChanged: settingsDialog.host = text
                    placeholderText: "localhost"
                    Layout.fillWidth: true
                }
                Label {
                    text: ":"
                }
                SpinBox {
                    id: portBox
                    value: settingsDialog.port
                    onValueChanged: settingsDialog.port = value
                    from: 1
                    to: 65535
                    stepSize: 1
                    Layout.preferredWidth: 80
                }
            }
        }
    }
    
    onAccepted: {
        AppBridge.setPreset(settingsDialog.preset);
        AppBridge.setGlobalSpeedLimit(settingsDialog.globalLimit);
        // Guardar configuración en el futuro
    }
}