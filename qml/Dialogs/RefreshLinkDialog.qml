import QtQuick 2.15
import QtQuick.Controls 2.15
import QtQuick.Layouts 2.15
import ".."

Dialog {
    id: refreshDialog
    title: "Actualizar Enlace"
    standardButtons: Dialog.Ok | Dialog.Cancel
    modal: true
    width: 400
    height: 220
    
    property string newUrl: ""
    property string cookies: ""
    property string headers: ""
    
    contentItem: Item {
        anchors.fill: parent
        
        ColumnLayout {
            anchors.fill: parent
            anchors.margins: Theme.spacingMedium
            spacing: Theme.spacingMedium
            
            Label {
                text: "Nuevo URL:"
                font.pixelSize: Theme.fontSizeSmall
            }
            TextField {
                id: urlField
                text: refreshDialog.newUrl
                onTextChanged: refreshDialog.newUrl = text
                placeholderText: "Nuevo enlace de descarga"
                Layout.fillWidth: true
                height: 32
            }
            
            Label {
                text: "Cookies (opcional):"
                font.pixelSize: Theme.fontSizeSmall
            }
            TextArea {
                id: cookiesField
                text: refreshDialog.cookies
                onTextChanged: refreshDialog.cookies = text
                placeholderText: "Formato JSON o texto plano"
                Layout.fillWidth: true
                height: 40
            }
            
            Label {
                text: "Headers (opcional):"
                font.pixelSize: Theme.fontSizeSmall
            }
            TextArea {
                id: headersField
                text: refreshDialog.headers
                onTextChanged: refreshDialog.headers = text
                placeholderText: "Formato JSON o texto plano"
                Layout.fillWidth: true
                height: 40
            }
        }
    }
    
    onAccepted: {
        AppBridge.refreshLink("", refreshDialog.newUrl);  // taskId vacío para nuevo enlace
    }
}