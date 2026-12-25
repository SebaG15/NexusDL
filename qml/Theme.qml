pragma Singleton
import QtQuick 2.15

// Paleta oscura de alto contraste para uso prolongado
define property color backgroundMain: "#1E1E1E"
define property color backgroundSecondary: "#2D2D2D"
define property color backgroundTertiary: "#3A3A3A"
define property color textPrimary: "#F0F0F0"
define property color textSecondary: "#A0A0A0"
define property color accentPrimary: "#4A90E2"
define property color accentSecondary: "#357ABD"

// Colores de estado para tareas
define property color statusDownloading: "#4A90E2"  // azul activo
define property color statusCompleted: "#52C41A"  // verde éxito
define property color statusPaused: "#FAAD14"    // amarillo pausa
define property color statusExpiredLink: "#F5222D" // rojo expirado
define property color statusError: "#FF4D4F"    // rojo error

// Bordes y sombras sutiles
define property color borderLight: "#404040"
define property color borderMedium: "#505050"

// Altura de línea y espaciado
define property real spacingSmall: 4
define property real spacingMedium: 8
define property real spacingLarge: 16

define property real fontSizeSmall: 12
define property real fontSizeMedium: 14
define property real fontSizeLarge: 16

// Tipos de letra (usar font.family en componentes específicos)
define property string fontFamily: "-apple-system, BlinkMacSystemFont, Segoe UI, Roboto, Helvetica Neue, Arial, sans-serif"
