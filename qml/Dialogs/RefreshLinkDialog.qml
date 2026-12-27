import QtQuick 2.15
import QtQuick.Controls 2.15
import QtQuick.Layouts 2.15
import ".."
import "../Components"

AppDialog {
    id: refreshDialog
    objectName: "refreshLinkDialog"
    titleText: "Refrescar enlace"
    acceptText: "Actualizar y reanudar"
    cancelText: "Cancelar"
    width: 620
    height: 460

    property var appBridge: typeof AppBridge !== "undefined" ? AppBridge : null
    property string taskId: ""
    property alias newUrl: urlField.text
    property alias cookies: cookiesField.text
    property alias headers: headersField.text
    property string formError: ""

    onAboutToShow: refreshDialog.formError = ""

    acceptHandler: function() {
        if (refreshDialog.newUrl.trim().length === 0) {
            refreshDialog.formError = "Pega el nuevo enlace de descarga.";
            return;
        }
        if (!refreshDialog.appBridge) {
            refreshDialog.formError = "El puente de la aplicación no está disponible.";
            return;
        }
        refreshDialog.appBridge.refreshLink(refreshDialog.taskId, refreshDialog.newUrl.trim());
        refreshDialog.formError = "";
        refreshDialog.accept();
    }

    Text {
        text: "Nuevo enlace"
        color: Theme.textSecondary
        font.pixelSize: Theme.fontSmall
        font.weight: Font.DemiBold
    }
    AppTextField {
        id: urlField
        objectName: "refreshUrlField"
        Layout.fillWidth: true
        placeholderText: "Nuevo enlace de descarga"
    }

    Text {
        text: "Cookies (opcional)"
        color: Theme.textSecondary
        font.pixelSize: Theme.fontSmall
        font.weight: Font.DemiBold
    }
    AppTextArea {
        id: cookiesField
        objectName: "refreshCookiesField"
        Layout.fillWidth: true
        Layout.preferredHeight: 64
        placeholderText: "Formato JSON o texto plano"
    }

    Text {
        text: "Headers (opcional)"
        color: Theme.textSecondary
        font.pixelSize: Theme.fontSmall
        font.weight: Font.DemiBold
    }
    AppTextArea {
        id: headersField
        objectName: "refreshHeadersField"
        Layout.fillWidth: true
        Layout.preferredHeight: 64
        placeholderText: "Formato JSON o texto plano"
    }

    Text {
        Layout.fillWidth: true
        visible: refreshDialog.formError !== ""
        text: refreshDialog.formError
        color: Theme.statusError
        font.pixelSize: Theme.fontSmall
        wrapMode: Text.Wrap
    }
}
