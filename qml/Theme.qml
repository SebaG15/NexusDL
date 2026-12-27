pragma Singleton
import QtQuick 2.15

QtObject {
    // Paleta moderna estilo Linear / GitHub Dark / FDM
    readonly property color bgBase: "#0D1117"
    readonly property color bgPanel: "#131822"
    readonly property color bgCard: "#181F2C"
    readonly property color bgInput: "#0B0F17"
    readonly property color border: "#2B3445"
    readonly property color borderFocus: "#3B82F6"
    readonly property color hover: "#20293A"
    readonly property color selected: "#1B2D4A"

    readonly property color textPrimary: "#E6EDF3"
    readonly property color textSecondary: "#8B949E"
    readonly property color textMuted: "#6E7681"

    readonly property color accent: "#3B82F6"
    readonly property color accentHover: "#2563EB"
    readonly property color statusDownloading: "#38BDF8"
    readonly property color statusCompleted: "#22C55E"
    readonly property color statusPaused: "#F59E0B"
    readonly property color statusExpired: "#A855F7"
    readonly property color statusError: "#EF4444"

    // Radios consistentes 6 / 8 / 12
    readonly property real radiusSm: 6
    readonly property real radiusMd: 8
    readonly property real radiusLg: 12
    readonly property int borderWidth: 1

    // Espaciado 4 / 8 / 12 / 16 / 20
    readonly property real space1: 4
    readonly property real space2: 8
    readonly property real space3: 12
    readonly property real space4: 16
    readonly property real space5: 20

    // Tipografía
    readonly property int fontSmall: 11
    readonly property int fontBody: 12
    readonly property int fontMedium: 13
    readonly property int fontLarge: 16
    readonly property int fontTitle: 18
    readonly property string monoFont: "monospace"

    // Compatibilidad con nombres anteriores
    readonly property color backgroundMain: bgBase
    readonly property color backgroundSecondary: bgPanel
    readonly property color backgroundTertiary: bgCard
    readonly property color textPrimaryOld: textPrimary
    readonly property color accentPrimary: accent
    readonly property color accentSecondary: accentHover
    readonly property color statusExpiredLink: statusExpired
    readonly property color borderLight: border
    readonly property color borderMedium: border
    readonly property real spacingSmall: space1
    readonly property real spacingMedium: space2
    readonly property real spacingLarge: space4
    readonly property real fontSizeSmall: fontSmall
    readonly property real fontSizeMedium: fontMedium
    readonly property real fontSizeLarge: fontLarge
    readonly property string fontFamily: "Sans Serif"
}
