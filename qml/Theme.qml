pragma Singleton
import QtQuick 2.15

QtObject {
    // Paleta oscura de alto contraste para uso prolongado
    readonly property color backgroundMain: "#1E1E1E"
    readonly property color backgroundSecondary: "#2D2D2D"
    readonly property color backgroundTertiary: "#3A3A3A"
    readonly property color textPrimary: "#F0F0F0"
    readonly property color textSecondary: "#A0A0A0"
    readonly property color accentPrimary: "#4A90E2"
    readonly property color accentSecondary: "#357ABD"

    // Colores de estado para tareas
    readonly property color statusDownloading: "#4A90E2"  // azul activo
    readonly property color statusCompleted: "#52C41A"    // verde éxito
    readonly property color statusPaused: "#FAAD14"       // amarillo pausa
    readonly property color statusExpiredLink: "#F5222D"  // rojo expirado
    readonly property color statusError: "#FF4D4F"        // rojo error

    // Bordes y sombras sutiles
    readonly property color borderLight: "#404040"
    readonly property color borderMedium: "#505050"

    // Altura de línea y espaciado
    readonly property real spacingSmall: 4
    readonly property real spacingMedium: 8
    readonly property real spacingLarge: 16

    readonly property real fontSizeSmall: 12
    readonly property real fontSizeMedium: 14
    readonly property real fontSizeLarge: 16

    // Tipos de letra (usar font.family en componentes específicos)
    readonly property string fontFamily: "-apple-system, BlinkMacSystemFont, Segoe UI, Roboto, Helvetica Neue, Arial, sans-serif"
}
