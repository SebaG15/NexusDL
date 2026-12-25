import QtQuick 2.15
import QtQuick.Controls 2.15
import QtQuick.Layouts 2.15
import ".."

Dialog {
    id: addDialog
    title: "Añadir Descarga"
    standardButtons: Dialog.Ok | Dialog.Cancel
    modal: true
    width: 400
    height: 260
    
    property string url: ""
    property string filename: ""
    property string destDir: ""
    property string engine: "aria2"
    property string mirrors: ""
    property int speedLimit: 0
    
    contentItem: Item {
        anchors.fill: parent
        
        ColumnLayout {
            anchors.fill: parent
            anchors.margins: Theme.spacingMedium
            spacing: Theme.spacingMedium
            
            Label {
                text: "URL:"
                font.pixelSize: Theme.fontSizeSmall
            }
            TextField {
                id: urlField
                text: addDialog.url
                onTextChanged: addDialog.url = text
                placeholderText: "Pegar URL aquí..."
                Layout.fillWidth: true
                height: 32
            }
            
            Label {
                text: "Nombre (opcional):"
                font.pixelSize: Theme.fontSizeSmall
            }
            TextField {
                id: filenameField
                text: addDialog.filename
                onTextChanged: addDialog.filename = text
                placeholderText: "Nombre de archivo predeterminado"
                Layout.fillWidth: true
                height: 32
            }
            
            Label {
                text: "Carpeta destino:"
                font.pixelSize: Theme.fontSizeSmall
            }
            TextField {
                id: destDirField
                text: addDialog.destDir
                onTextChanged: addDialog.destDir = text
                placeholderText: "/ruta/por/defecto"
                Layout.fillWidth: true
                height: 32
            }
            
            Label {
                text: "Motor:"
                font.pixelSize: Theme.fontSizeSmall
            }
            ComboBox {
                id: engineCombo
                model: ["aria2", "rclone"]
                currentIndex: addDialog.engine === "aria2" ? 0 : 1
                onCurrentIndexChanged: addDialog.engine = currentText
                Layout.fillWidth: true
            }
            
            Label {
                text: "Mirrors (separados por línea):"
                font.pixelSize: Theme.fontSizeSmall
            }
            TextArea {
                id: mirrorsField
                text: addDialog.mirrors
                onTextChanged: addDialog.mirrors = text
                placeholderText: "mirror1.com\nmirror2.com"
                Layout.fillWidth: true
                Layout.preferredHeight: 60
            }
            
            Label {
                text: "Límite de velocidad (KB/s):"
                font.pixelSize: Theme.fontSizeSmall
            }
            SpinBox {
                id: speedBox
                value: addDialog.speedLimit
                onValueChanged: addDialog.speedLimit = value
                from: 0
                to: 1024 * 1024
                stepSize: 1024
                Layout.fillWidth: true
            }
        }
    }
    
    onAccepted: {
        // Llamar al bridge para analizar y añadir
        AppBridge.explainUrl(addDialog.url);
        AppBridge.addDownload(addDialog.url, addDialog.filename, addDialog.destDir, {engine: addDialog.engine, mirrors: addDialog.mirrors, speedLimit: addDialog.speedLimit});
    }
}