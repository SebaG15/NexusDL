import QtQuick 2.15
import QtQuick.Controls 2.15
import QtQuick.Layouts 2.15
import ".."

Dialog {
    id: sidecarsDialog
    title: "Sidecars"
    standardButtons: Dialog.Close
    modal: true
    width: 500
    height: 300
    
    property var sidecars: [
        {name: "aria2c", status: "running", version: "1.36.0", path: "/usr/local/bin/aria2c", warnings: []},
        {name: "rclone", status: "stopped", version: "1.62.0", path: "/usr/local/bin/rclone", warnings: ["rclone config not found"]},
        {name: "ffmpeg", status: "available", version: "4.4.0", path: "/usr/bin/ffmpeg", warnings: []}
    ]
    
    contentItem: Item {
        anchors.fill: parent
        
        ListView {
            id: sidecarsList
            anchors.fill: parent
            model: sidecarsDialog.sidecars
            delegate: Item {
                height: 60
                width: ListView.view ? ListView.view.width : 0
                
                Rectangle {
                    anchors.fill: parent
                    color: Theme.backgroundSecondary
                    radius: 4
                    border.color: Theme.borderLight
                    border.width: 1
                    
                    ColumnLayout {
                        anchors.fill: parent
                        anchors.margins: Theme.spacingMedium
                        spacing: Theme.spacingSmall
                        
                        RowLayout {
                            spacing: Theme.spacingMedium
                            Layout.fillWidth: true
                            
                            Label {
                                text: modelData.name
                                font.bold: true
                                color: Theme.textPrimary
                                font.pixelSize: Theme.fontSizeMedium
                            }
                            Item {
                                Layout.fillWidth: true
                            }
                            Rectangle {
                                width: 80
                                height: 24
                                color: {
                                    switch(modelData.status) {
                                        case "running": return Theme.statusDownloading;
                                        case "completed": return Theme.statusCompleted;
                                        case "available": return Theme.statusPaused;
                                        case "stopped": return Theme.borderMedium;
                                        default: return Theme.statusError;
                                    }
                                }
                                radius: 4
                            }
                        }
                        
                        RowLayout {
                            spacing: Theme.spacingMedium
                            Layout.fillWidth: true
                            
                            Label {
                                text: "Versión: " + modelData.version
                                color: Theme.textSecondary
                                font.pixelSize: Theme.fontSizeSmall
                            }
                            Label {
                                text: modelData.path
                                color: Theme.textSecondary
                                font.pixelSize: Theme.fontSizeSmall
                                elide: Text.ElideRight
                                maximumLineCount: 1
                            }
                        }
                        
                        Flow {
                            spacing: Theme.spacingSmall
                            Layout.fillWidth: true
                            
                            Repeater {
                                model: modelData.warnings
                                delegate: Rectangle {
                                    color: Theme.statusError
                                    radius: 4
                                    width: 16
                                    height: 16
                                    
                                    Text {
                                        anchors.centerIn: parent
                                        text: "!"
                                        color: Theme.textPrimary
                                        font.pixelSize: 10
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}