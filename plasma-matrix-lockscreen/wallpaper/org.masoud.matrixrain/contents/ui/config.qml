import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kquickcontrols as KQuickControls
import org.kde.kirigami as Kirigami

Kirigami.FormLayout {
    id: root
    twinFormLayouts: parentLayout

    property alias cfg_Color: colorButton.color
    property real cfg_Speed: 1.0
    property int cfg_FontSize: 20
    property real cfg_Density: 0.88
    property real cfg_CrtStrength: 0.55
    property real cfg_GlitchRate: 1.0
    property alias formLayout: root

    KQuickControls.ColorButton {
        id: colorButton
        Kirigami.FormData.label: "Phosphor Color:"
        dialogTitle: "Select Matrix Phosphor Color"
    }

    RowLayout {
        Kirigami.FormData.label: "Rain Speed:"
        QQC2.Slider {
            id: speedSlider
            from: 0.25
            to: 2.5
            stepSize: 0.05
            value: root.cfg_Speed
            onMoved: root.cfg_Speed = value
        }
        QQC2.Label {
            text: Number(root.cfg_Speed).toFixed(2) + "x"
            Layout.minimumWidth: Kirigami.Units.gridUnit * 2.5
        }
    }

    RowLayout {
        Kirigami.FormData.label: "Character Size:"
        QQC2.Slider {
            id: sizeSlider
            from: 12
            to: 36
            stepSize: 1
            value: root.cfg_FontSize
            onMoved: root.cfg_FontSize = Math.round(value)
        }
        QQC2.Label {
            text: root.cfg_FontSize + " px"
            Layout.minimumWidth: Kirigami.Units.gridUnit * 2.5
        }
    }

    RowLayout {
        Kirigami.FormData.label: "Stream Density:"
        QQC2.Slider {
            id: densitySlider
            from: 0.2
            to: 1.0
            stepSize: 0.02
            value: root.cfg_Density
            onMoved: root.cfg_Density = value
        }
        QQC2.Label {
            text: Math.round(root.cfg_Density * 100) + "%"
            Layout.minimumWidth: Kirigami.Units.gridUnit * 2.5
        }
    }

    RowLayout {
        Kirigami.FormData.label: "CRT Monitor Effect:"
        QQC2.Slider {
            id: crtSlider
            from: 0.0
            to: 1.0
            stepSize: 0.05
            value: root.cfg_CrtStrength
            onMoved: root.cfg_CrtStrength = value
        }
        QQC2.Label {
            text: Math.round(root.cfg_CrtStrength * 100) + "%"
            Layout.minimumWidth: Kirigami.Units.gridUnit * 2.5
        }
    }

    RowLayout {
        Kirigami.FormData.label: "Glyph Glitch Rate:"
        QQC2.Slider {
            id: glitchSlider
            from: 0.0
            to: 2.5
            stepSize: 0.1
            value: root.cfg_GlitchRate
            onMoved: root.cfg_GlitchRate = value
        }
        QQC2.Label {
            text: Number(root.cfg_GlitchRate).toFixed(1) + "x"
            Layout.minimumWidth: Kirigami.Units.gridUnit * 2.5
        }
    }
}
