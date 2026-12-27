import QtQuick 2.15
import QtQuick.Controls 2.15
import QtQuick.Layouts 2.15
import QtQuick.Window 2.15
import "."
import "Dialogs"
import "Components"

ApplicationWindow {
    id: mainWindow

    // Ventana real y visible (raíz QQuickWindow)
    visible: true
    width: 1080
    height: 680
    minimumWidth: 900
    minimumHeight: 580
    title: "Aria2DM"
    color: Theme.bgBase

    // Referencias expuestas para integración y pruebas
    property var appBridge: typeof AppBridge !== "undefined" ? AppBridge : null
    property var taskModel: typeof TaskListModel !== "undefined" ? TaskListModel : null
    property alias addDownloadDialog: addDownloadDialogItem
    property alias refreshLinkDialog: refreshLinkDialogItem
    property alias settingsDialog: settingsDialogItem
    property alias sidecarsDialog: sidecarsDialogItem
    property alias welcomeDialog: welcomeDialogItem

    property string toastText: ""
    property string toastKind: "info"

    function formatBytes(bytes) {
        var b = Number(bytes) || 0;
        if (b <= 0) return "—";
        if (b < 1024) return b + " B";
        if (b < 1024 * 1024) return (b / 1024).toFixed(1) + " KB";
        if (b < 1024 * 1024 * 1024) return (b / (1024 * 1024)).toFixed(1) + " MB";
        return (b / (1024 * 1024 * 1024)).toFixed(2) + " GB";
    }

    function formatSpeed(bps) {
        var b = Number(bps) || 0;
        if (b <= 0) return "0.0 MB/s";
        return (b / (1024 * 1024)).toFixed(1) + " MB/s";
    }

    function formatEta(seconds, status) {
        if (status === "complete" || status === "completed") return "—";
        var s = Number(seconds) || 0;
        if (s <= 0) return "—";
        if (s < 60) return s + " s";
        if (s < 3600) return Math.floor(s / 60) + " min";
        var h = Math.floor(s / 3600);
        var m = Math.floor((s % 3600) / 60);
        return h + " h " + m + " min";
    }

    function engineShort(engine) {
        switch (engine) {
            case "native_http": return "Nativo";
            case "aria2c": return "aria2c";
            case "torrent": return "libtorrent";
            case "cloud": return "rclone";
            case "m3u8": return "N_m3u8DL-RE";
            case "yt_dlp": return "yt-dlp";
            case "gallery": return "gallery-dl";
            case "": return "auto";
            default: return String(engine);
        }
    }

    function showToast(message, kind) {
        if (!message) return;
        mainWindow.toastText = message;
        mainWindow.toastKind = kind || "info";
        toastTimer.restart();
    }

    function handleDrop(drop) {
        var text = drop.text ? String(drop.text).trim() : "";
        if (text === "" && drop.hasUrls && drop.urls.length > 0) {
            for (var i = 0; i < drop.urls.length; i++) {
                var candidate = String(drop.urls[i]);
                if (candidate.indexOf("http://") === 0 || candidate.indexOf("https://") === 0 ||
                    candidate.indexOf("magnet:") === 0 || candidate.indexOf("ftp://") === 0 ||
                    candidate.indexOf("sftp://") === 0 || candidate.indexOf("rclone://") === 0) {
                    text = candidate;
                    break;
                }
            }
        }
        if (text !== "" && (text.indexOf("://") > 0 || text.indexOf("magnet:") === 0 || text.indexOf(":") > 0)) {
            addDownloadDialogItem.url = text;
            addDownloadDialogItem.open();
        }
    }

    // Diálogos reutilizables
    AddDownloadDialog { id: addDownloadDialogItem; objectName: "addDownloadDialog" }
    RefreshLinkDialog { id: refreshLinkDialogItem; objectName: "refreshLinkDialog" }
    SettingsDialog { id: settingsDialogItem; objectName: "settingsDialog" }
    SidecarsDialog { id: sidecarsDialogItem; objectName: "sidecarsDialog" }
    WelcomeDialog { id: welcomeDialogItem; objectName: "welcomeDialog" }

    Timer {
        id: toastTimer
        interval: 3600
        repeat: false
        onTriggered: mainWindow.toastText = ""
    }

    Timer {
        id: pollTimer
        interval: 1500
        running: true
        repeat: true
        onTriggered: {
            if (!mainWindow.appBridge) return;
            mainWindow.appBridge.refreshStatus();
            if (mainWindow.appBridge.connected) {
                mainWindow.appBridge.refreshTasks();
            }
        }
    }

    Component.onCompleted: {
        if (mainWindow.appBridge) {
            mainWindow.appBridge.refreshStatus();
            if (mainWindow.appBridge.connected) mainWindow.appBridge.refreshTasks();
        }
    }

    Connections {
        target: mainWindow.appBridge
        function onToastChanged() {
            if (mainWindow.appBridge && mainWindow.appBridge.toast_message) {
                mainWindow.showToast(mainWindow.appBridge.toast_message, mainWindow.appBridge.toast_kind);
            }
        }
        function onTasksChanged() {
        }
    }

    DropArea {
        anchors.fill: parent
        keys: ["text/uri-list", "text/plain"]
        onDropped: function(drop) {
            mainWindow.handleDrop(drop);
            drop.accept();
        }
    }

    // ================= BARRA SUPERIOR (56 px) =================
    Rectangle {
        id: topBar
        anchors.top: parent.top
        anchors.left: parent.left
        anchors.right: parent.right
        height: 56
        color: Theme.bgPanel

        Rectangle {
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.bottom: parent.bottom
            height: 1
            color: Theme.border
        }

        RowLayout {
            anchors.fill: parent
            anchors.leftMargin: 12
            anchors.rightMargin: 12
            spacing: 6

            Row {
                spacing: 8
                Rectangle {
                    width: 26
                    height: 26
                    radius: 6
                    color: Theme.accent
                    anchors.verticalCenter: parent.verticalCenter
                    Text {
                        anchors.centerIn: parent
                        text: "A"
                        color: "#FFFFFF"
                        font.pixelSize: 15
                        font.bold: true
                    }
                }
                Text {
                    text: "Aria2DM"
                    color: Theme.textPrimary
                    font.pixelSize: 16
                    font.bold: true
                    anchors.verticalCenter: parent.verticalCenter
                }
            }

            AppButton {
                objectName: "addUrlButton"
                text: "+ Añadir URL"
                variant: "primary"
                onClicked: addDownloadDialogItem.open()
            }

            AppButton {
                objectName: "pauseButton"
                text: "Pausar"
                variant: "secondary"
                enabled: mainWindow.appBridge && mainWindow.appBridge.selected_task_id !== "" &&
                         mainWindow.appBridge.selected_task_status !== "paused" &&
                         mainWindow.appBridge.selected_task_status !== "complete" &&
                         mainWindow.appBridge.selected_task_status !== "error"
                onClicked: {
                    if (mainWindow.appBridge && mainWindow.appBridge.selected_task_id) {
                        mainWindow.appBridge.pauseTask(mainWindow.appBridge.selected_task_id);
                    }
                }
            }
            AppButton {
                objectName: "resumeButton"
                text: "Reanudar"
                variant: "secondary"
                enabled: mainWindow.appBridge && mainWindow.appBridge.selected_task_id !== "" &&
                         mainWindow.appBridge.selected_task_status !== "active" &&
                         mainWindow.appBridge.selected_task_status !== "complete"
                onClicked: {
                    if (mainWindow.appBridge && mainWindow.appBridge.selected_task_id) {
                        mainWindow.appBridge.resumeTask(mainWindow.appBridge.selected_task_id);
                    }
                }
            }
            AppButton {
                objectName: "cancelButton"
                text: "Cancelar"
                variant: "secondary"
                enabled: mainWindow.appBridge && mainWindow.appBridge.selected_task_id !== ""
                onClicked: {
                    if (mainWindow.appBridge && mainWindow.appBridge.selected_task_id) {
                        mainWindow.appBridge.cancelTask(mainWindow.appBridge.selected_task_id);
                    }
                }
            }

            Item { Layout.fillWidth: true }

            // Indicador de conexión (clic para reconectar)
            Rectangle {
                id: connectionIndicator
                objectName: "connectionIndicator"
                Layout.preferredHeight: 30
                Layout.preferredWidth: connRow.implicitWidth + 18
                radius: Theme.radiusSm
                color: connMouse.containsMouse ? Theme.hover : Theme.bgCard
                border.width: 1
                border.color: (mainWindow.appBridge && mainWindow.appBridge.connected) ? "#1F6F43" : "#5A3030"

                Row {
                    id: connRow
                    anchors.centerIn: parent
                    spacing: 6
                    Rectangle {
                        width: 8
                        height: 8
                        radius: 4
                        anchors.verticalCenter: parent.verticalCenter
                        color: (mainWindow.appBridge && mainWindow.appBridge.connected) ? Theme.statusCompleted : Theme.statusError
                    }
                    Text {
                        text: (mainWindow.appBridge && mainWindow.appBridge.connected) ? "Conectado" : "Desconectado"
                        color: (mainWindow.appBridge && mainWindow.appBridge.connected) ? Theme.statusCompleted : Theme.statusError
                        font.pixelSize: Theme.fontBody
                        font.weight: Font.DemiBold
                    }
                }
                MouseArea {
                    id: connMouse
                    anchors.fill: parent
                    hoverEnabled: true
                    onClicked: {
                        if (mainWindow.appBridge) {
                            if (!mainWindow.appBridge.connectDaemon()) {
                                mainWindow.showToast("No se pudo conectar con el daemon.", "error");
                            }
                        }
                    }
                }
            }

            AppComboBox {
                objectName: "presetSelector"
                Layout.preferredWidth: 108
                model: ["eco", "balanced", "turbo"]
                currentIndex: {
                    var p = mainWindow.appBridge ? mainWindow.appBridge.preset : "balanced";
                    if (p === "eco") return 0;
                    if (p === "turbo") return 2;
                    return 1;
                }
                onActivated: {
                    if (mainWindow.appBridge) mainWindow.appBridge.setPreset(currentText);
                }
            }

            Text {
                objectName: "globalSpeedLabel"
                text: "↓ " + mainWindow.formatSpeed(mainWindow.appBridge ? mainWindow.appBridge.global_speed : 0)
                color: Theme.textSecondary
                font.family: Theme.monoFont
                font.pixelSize: Theme.fontSmall
            }

            AppButton {
                objectName: "sidecarsButton"
                text: "Sidecars"
                variant: "secondary"
                onClicked: sidecarsDialogItem.open()
            }
            AppButton {
                objectName: "settingsButton"
                text: "Ajustes"
                variant: "secondary"
                onClicked: settingsDialogItem.open()
            }
        }
    }

    // ================= SIDEBAR IZQUIERDA (196 px) =================
    Rectangle {
        id: sidebar
        anchors.top: topBar.bottom
        anchors.bottom: parent.bottom
        anchors.left: parent.left
        width: 196
        color: Theme.bgPanel

        Rectangle {
            anchors.top: parent.top
            anchors.bottom: parent.bottom
            anchors.right: parent.right
            width: 1
            color: Theme.border
        }

        ColumnLayout {
            anchors.fill: parent
            anchors.margins: 10
            spacing: 4

            Text {
                Layout.leftMargin: 8
                Layout.topMargin: 4
                Layout.bottomMargin: 4
                text: "BIBLIOTECA"
                color: Theme.textMuted
                font.pixelSize: 10
                font.bold: true
                font.letterSpacing: 0.8
            }

            Repeater {
                model: [
                    { label: "Todas", value: "Todas", key: "Todas" },
                    { label: "Descargando", value: "downloading", key: "downloading" },
                    { label: "Pausadas", value: "paused", key: "paused" },
                    { label: "Completadas", value: "completed", key: "completed" },
                    { label: "Expiradas", value: "expired", key: "expired" },
                    { label: "Error", value: "error", key: "error" }
                ]
                delegate: Rectangle {
                    Layout.fillWidth: true
                    Layout.preferredHeight: 34
                    radius: Theme.radiusSm
                    color: {
                        var active = mainWindow.appBridge && mainWindow.appBridge.category_filter === modelData.value;
                        if (active) return Theme.selected;
                        return catMouse.containsMouse ? Theme.hover : "transparent";
                    }

                    Rectangle {
                        visible: mainWindow.appBridge && mainWindow.appBridge.category_filter === modelData.value
                        anchors.left: parent.left
                        anchors.verticalCenter: parent.verticalCenter
                        width: 3
                        height: 18
                        radius: 2
                        color: Theme.accent
                    }

                    RowLayout {
                        anchors.fill: parent
                        anchors.leftMargin: 12
                        anchors.rightMargin: 10
                        spacing: 4
                        Text {
                            Layout.fillWidth: true
                            text: modelData.label
                            color: (mainWindow.appBridge && mainWindow.appBridge.category_filter === modelData.value)
                                ? Theme.textPrimary : Theme.textSecondary
                            font.pixelSize: Theme.fontBody
                            font.weight: (mainWindow.appBridge && mainWindow.appBridge.category_filter === modelData.value)
                                ? Font.DemiBold : Font.Normal
                            elide: Text.ElideRight
                        }
                        Text {
                            text: String(mainWindow.appBridge && mainWindow.appBridge.task_counts
                                ? (mainWindow.appBridge.task_counts[modelData.key] || 0) : 0)
                            color: Theme.textMuted
                            font.family: Theme.monoFont
                            font.pixelSize: Theme.fontSmall
                        }
                    }

                    MouseArea {
                        id: catMouse
                        anchors.fill: parent
                        hoverEnabled: true
                        onClicked: {
                            if (mainWindow.appBridge) mainWindow.appBridge.setCategory(modelData.value);
                        }
                    }
                }
            }

            Item { Layout.fillHeight: true }

            // Tarjeta inferior compacta: preset + RAM + extensión
            Rectangle {
                Layout.fillWidth: true
                Layout.preferredHeight: infoColumn.implicitHeight + 18
                radius: Theme.radiusMd
                color: Theme.bgCard
                border.width: 1
                border.color: Theme.border

                ColumnLayout {
                    id: infoColumn
                    anchors.left: parent.left
                    anchors.right: parent.right
                    anchors.verticalCenter: parent.verticalCenter
                    anchors.leftMargin: 10
                    anchors.rightMargin: 10
                    spacing: 4

                    Text {
                        text: "MODO ACTIVO"
                        color: Theme.textMuted
                        font.pixelSize: 10
                        font.bold: true
                        font.letterSpacing: 0.6
                    }
                    Text {
                        Layout.fillWidth: true
                        text: mainWindow.appBridge ? mainWindow.appBridge.hardware_summary : "—"
                        color: Theme.textSecondary
                        font.pixelSize: Theme.fontSmall
                        wrapMode: Text.Wrap
                    }
                    Text {
                        Layout.fillWidth: true
                        text: mainWindow.appBridge ? mainWindow.appBridge.extension_status : "—"
                        color: (mainWindow.appBridge && String(mainWindow.appBridge.extension_status).indexOf("lista") >= 0)
                            ? Theme.statusCompleted : Theme.statusPaused
                        font.pixelSize: Theme.fontSmall
                        wrapMode: Text.Wrap
                    }
                    AppButton {
                        Layout.fillWidth: true
                        text: "Asistente de extensión"
                        variant: "ghost"
                        onClicked: welcomeDialogItem.open()
                    }
                }
            }
        }
    }

    // ================= ÁREA CENTRAL =================
    Rectangle {
        id: centralArea
        anchors.top: topBar.bottom
        anchors.bottom: detailPanel.top
        anchors.left: sidebar.right
        anchors.right: parent.right
        color: Theme.bgBase

        // Encabezados de columna
        Rectangle {
            id: headerRow
            anchors.top: parent.top
            anchors.left: parent.left
            anchors.right: parent.right
            height: 34
            color: Theme.bgBase

            RowLayout {
                anchors.fill: parent
                anchors.leftMargin: 14
                anchors.rightMargin: 26
                spacing: 8

                Text { Layout.fillWidth: true; text: "ARCHIVO"; color: Theme.textMuted; font.pixelSize: 10; font.bold: true; font.letterSpacing: 0.6 }
                Text { Layout.preferredWidth: 84; horizontalAlignment: Text.AlignRight; text: "TAMAÑO"; color: Theme.textMuted; font.pixelSize: 10; font.bold: true; font.letterSpacing: 0.6 }
                Text { Layout.preferredWidth: 140; text: "PROGRESO"; color: Theme.textMuted; font.pixelSize: 10; font.bold: true; font.letterSpacing: 0.6 }
                Text { Layout.preferredWidth: 84; horizontalAlignment: Text.AlignRight; text: "VELOCIDAD"; color: Theme.textMuted; font.pixelSize: 10; font.bold: true; font.letterSpacing: 0.6 }
                Text { Layout.preferredWidth: 56; horizontalAlignment: Text.AlignRight; text: "ETA"; color: Theme.textMuted; font.pixelSize: 10; font.bold: true; font.letterSpacing: 0.6 }
                Text { Layout.preferredWidth: 122; text: "MOTOR"; color: Theme.textMuted; font.pixelSize: 10; font.bold: true; font.letterSpacing: 0.6 }
                Text { Layout.preferredWidth: 96; text: "ESTADO"; color: Theme.textMuted; font.pixelSize: 10; font.bold: true; font.letterSpacing: 0.6 }
            }

            Rectangle {
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.bottom: parent.bottom
                height: 1
                color: Theme.border
            }
        }

        // Lista virtualizada de descargas (filas de 56 px)
        ListView {
            id: taskListView
            objectName: "taskListView"
            anchors.top: headerRow.bottom
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.bottom: parent.bottom
            clip: true
            model: mainWindow.taskModel
            boundsBehavior: Flickable.StopAtBounds
            spacing: 0

            delegate: Item {
                id: taskRow
                height: 56
                width: ListView.view ? ListView.view.width : 0

                readonly property bool selected: mainWindow.appBridge && mainWindow.appBridge.selected_task_id === taskId
                // OJO: dentro de StatusBadge su propia propiedad `status` sombrea el rol del modelo.
                readonly property string taskStatus: status !== undefined ? String(status) : "pending"

                Rectangle {
                    anchors.fill: parent
                    color: taskRow.selected ? Theme.selected : (rowHover.containsMouse ? Theme.hover : "transparent")
                }
                Rectangle {
                    visible: taskRow.selected
                    anchors.left: parent.left
                    anchors.top: parent.top
                    anchors.bottom: parent.bottom
                    width: 3
                    color: Theme.accent
                }
                Rectangle {
                    anchors.left: parent.left
                    anchors.right: parent.right
                    anchors.bottom: parent.bottom
                    height: 1
                    color: Theme.border
                    opacity: 0.55
                }

                RowLayout {
                    anchors.fill: parent
                    anchors.leftMargin: 14
                    anchors.rightMargin: 18
                    spacing: 8

                    // Archivo + URL / cadena de fallback
                    ColumnLayout {
                        Layout.fillWidth: true
                        Layout.minimumWidth: 120
                        spacing: 2

                        Text {
                            Layout.fillWidth: true
                            text: filename !== undefined ? filename : ""
                            color: Theme.textPrimary
                            font.pixelSize: Theme.fontMedium
                            font.weight: Font.Medium
                            elide: Text.ElideMiddle
                            maximumLineCount: 1
                        }
                        Text {
                            Layout.fillWidth: true
                            text: {
                                if (errorMessage && errorMessage.length > 0) return errorMessage;
                                if (engineChain && engineChain.length > 0) return engineChain;
                                return url || "";
                            }
                            color: (errorMessage && errorMessage.length > 0) ? Theme.statusError : Theme.textMuted
                            font.pixelSize: Theme.fontSmall
                            elide: Text.ElideRight
                            maximumLineCount: 1
                        }
                    }

                    // Tamaño
                    Text {
                        Layout.preferredWidth: 84
                        horizontalAlignment: Text.AlignRight
                        text: mainWindow.formatBytes(totalBytes)
                        color: Theme.textSecondary
                        font.family: Theme.monoFont
                        font.pixelSize: Theme.fontSmall
                    }

                    // Progreso: barra plana + porcentaje
                    ColumnLayout {
                        Layout.preferredWidth: 140
                        spacing: 4

                        Rectangle {
                            Layout.fillWidth: true
                            height: 6
                            radius: 3
                            color: Theme.bgInput
                            border.width: 1
                            border.color: Theme.border

                            Rectangle {
                                width: Math.max(0, Math.min(1, Number(progress) || 0)) * (parent.width - 2)
                                height: parent.height - 2
                                x: 1
                                y: 1
                                radius: 2
                                color: {
                                    if (status === "complete" || status === "completed") return Theme.statusCompleted;
                                    if (status === "paused") return Theme.statusPaused;
                                    if (status === "error") return Theme.statusError;
                                    if (status === "expired_link") return Theme.statusExpired;
                                    return Theme.statusDownloading;
                                }
                            }
                        }
                        Text {
                            Layout.fillWidth: true
                            horizontalAlignment: Text.AlignRight
                            text: Math.round((Number(progress) || 0) * 100) + "%"
                            color: Theme.textSecondary
                            font.family: Theme.monoFont
                            font.pixelSize: Theme.fontSmall
                        }
                    }

                    // Velocidad
                    Text {
                        Layout.preferredWidth: 84
                        horizontalAlignment: Text.AlignRight
                        text: mainWindow.formatSpeed(speedBps)
                        color: (speedBps > 0) ? Theme.statusDownloading : Theme.textSecondary
                        font.family: Theme.monoFont
                        font.pixelSize: Theme.fontSmall
                        elide: Text.ElideRight
                    }

                    // ETA
                    Text {
                        Layout.preferredWidth: 56
                        horizontalAlignment: Text.AlignRight
                        text: mainWindow.formatEta(etaSeconds, status)
                        color: Theme.textSecondary
                        font.family: Theme.monoFont
                        font.pixelSize: Theme.fontSmall
                        elide: Text.ElideRight
                    }

                    // Motor (pastilla)
                    Rectangle {
                        Layout.preferredWidth: 122
                        height: 22
                        radius: Theme.radiusSm
                        color: Theme.bgInput
                        border.width: 1
                        border.color: Theme.border

                        Text {
                            anchors.fill: parent
                            anchors.leftMargin: 8
                            anchors.rightMargin: 8
                            verticalAlignment: Text.AlignVCenter
                            horizontalAlignment: Text.AlignHCenter
                            text: mainWindow.engineShort(engine !== undefined ? engine : "")
                            color: Theme.textSecondary
                            font.pixelSize: Theme.fontSmall
                            elide: Text.ElideRight
                        }
                    }

                    // Estado
                    Item {
                        Layout.preferredWidth: 96
                        height: 24

                        StatusBadge {
                            objectName: "statusBadge_" + taskId
                            anchors.left: parent.left
                            anchors.verticalCenter: parent.verticalCenter
                            status: taskRow.taskStatus
                        }
                    }
                }

                MouseArea {
                    id: rowHover
                    anchors.fill: parent
                    hoverEnabled: true
                    onClicked: {
                        if (mainWindow.appBridge) mainWindow.appBridge.selectTask(taskId);
                    }
                }
            }
        }

        // Estado vacío elegante
        Item {
            id: emptyState
            objectName: "emptyState"
            anchors.fill: parent
            visible: taskListView.count === 0

            ColumnLayout {
                anchors.centerIn: parent
                width: Math.min(parent.width - 80, 520)
                spacing: 10

                Rectangle {
                    Layout.alignment: Qt.AlignHCenter
                    width: 52
                    height: 52
                    radius: 26
                    color: Theme.bgCard
                    border.width: 1
                    border.color: Theme.border
                    Text {
                        anchors.centerIn: parent
                        text: "⬇"
                        color: Theme.accent
                        font.pixelSize: 24
                    }
                }
                Text {
                    Layout.fillWidth: true
                    horizontalAlignment: Text.AlignHCenter
                    text: "Sin descargas todavía"
                    color: Theme.textPrimary
                    font.pixelSize: Theme.fontLarge
                    font.weight: Font.DemiBold
                }
                Text {
                    Layout.fillWidth: true
                    horizontalAlignment: Text.AlignHCenter
                    wrapMode: Text.Wrap
                    text: "Pulsa «+ Añadir URL», arrastra un enlace o descarga desde tu navegador. El motor se elige solo."
                    color: Theme.textSecondary
                    font.pixelSize: Theme.fontBody
                }
                AppButton {
                    Layout.alignment: Qt.AlignHCenter
                    text: "+ Añadir URL"
                    variant: "primary"
                    onClicked: addDownloadDialogItem.open()
                }
            }
        }
    }

    // ================= PANEL INFERIOR COMPACTO =================
    Rectangle {
        id: detailPanel
        anchors.left: sidebar.right
        anchors.right: parent.right
        anchors.bottom: parent.bottom
        height: 104
        color: Theme.bgPanel

        Rectangle {
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.top: parent.top
            height: 1
            color: Theme.border
        }

        RowLayout {
            anchors.fill: parent
            anchors.leftMargin: 14
            anchors.rightMargin: 14
            anchors.topMargin: 10
            anchors.bottomMargin: 10
            spacing: 16

            ColumnLayout {
                Layout.fillWidth: true
                spacing: 3

                Text {
                    objectName: "detailTitle"
                    Layout.fillWidth: true
                    text: (mainWindow.appBridge && mainWindow.appBridge.selected_task_title)
                        ? mainWindow.appBridge.selected_task_title
                        : "Selecciona una descarga para ver el detalle"
                    color: Theme.textPrimary
                    font.pixelSize: Theme.fontMedium
                    font.weight: Font.DemiBold
                    elide: Text.ElideMiddle
                    maximumLineCount: 1
                }
                Text {
                    Layout.fillWidth: true
                    text: (mainWindow.appBridge && mainWindow.appBridge.selected_task_url)
                        ? mainWindow.appBridge.selected_task_url
                        : "Motor elegido automáticamente · fallback visible si un motor no está disponible"
                    color: Theme.textMuted
                    font.pixelSize: Theme.fontSmall
                    elide: Text.ElideMiddle
                    maximumLineCount: 1
                }
                Text {
                    Layout.fillWidth: true
                    visible: mainWindow.appBridge && mainWindow.appBridge.selected_task_chain !== ""
                    text: mainWindow.appBridge ? mainWindow.appBridge.selected_task_chain : ""
                    color: Theme.statusDownloading
                    font.pixelSize: Theme.fontSmall
                    elide: Text.ElideRight
                    maximumLineCount: 1
                }
                Text {
                    Layout.fillWidth: true
                    visible: mainWindow.appBridge && mainWindow.appBridge.selected_task_error !== ""
                    text: mainWindow.appBridge ? mainWindow.appBridge.selected_task_error : ""
                    color: Theme.statusError
                    font.pixelSize: Theme.fontSmall
                    elide: Text.ElideRight
                    maximumLineCount: 1
                }
            }

            SegmentMap {
                id: segmentMap
                Layout.preferredWidth: 320
                Layout.preferredHeight: 38
                segmentsModel: mainWindow.taskModel
                segmentsData: mainWindow.appBridge ? mainWindow.appBridge.selected_segments : []
            }

            AppButton {
                objectName: "refreshLinkButton"
                text: "Refrescar enlace"
                variant: "secondary"
                visible: mainWindow.appBridge && mainWindow.appBridge.selected_task_status === "expired_link"
                onClicked: {
                    refreshLinkDialogItem.taskId = mainWindow.appBridge ? mainWindow.appBridge.selected_task_id : "";
                    refreshLinkDialogItem.newUrl = mainWindow.appBridge ? mainWindow.appBridge.selected_task_url : "";
                    refreshLinkDialogItem.open();
                }
            }
        }
    }

    // ================= TOAST DE NOTIFICACIONES =================
    Rectangle {
        id: toastBar
        objectName: "toastBar"
        z: 200
        visible: mainWindow.toastText !== ""
        anchors.horizontalCenter: parent.horizontalCenter
        anchors.bottom: parent.bottom
        anchors.bottomMargin: 120
        width: Math.min(parent.width - 80, toastLabel.implicitWidth + 36)
        height: Math.max(36, toastLabel.implicitHeight + 16)
        radius: Theme.radiusMd
        color: mainWindow.toastKind === "error" ? "#3B1D22" : (mainWindow.toastKind === "success" ? "#14331F" : Theme.bgCard)
        border.width: 1
        border.color: mainWindow.toastKind === "error" ? Theme.statusError
            : (mainWindow.toastKind === "success" ? Theme.statusCompleted : Theme.border)

        Text {
            id: toastLabel
            anchors.centerIn: parent
            width: Math.min(parent.width - 28, implicitWidth)
            text: mainWindow.toastText
            color: Theme.textPrimary
            font.pixelSize: Theme.fontBody
            horizontalAlignment: Text.AlignHCenter
            elide: Text.ElideRight
        }
        MouseArea {
            anchors.fill: parent
            onClicked: mainWindow.toastText = ""
        }
    }
}
