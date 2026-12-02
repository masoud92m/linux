/*
    SPDX-FileCopyrightText: 2014 Martin Klapetek <mklapetek@kde.org>
    SPDX-FileCopyrightText: 2026 David Edmundson <davidedmundson@kde.org>

    SPDX-License-Identifier: GPL-2.0-or-later
*/

import QtQuick
import QtQuick.Window
import org.kde.kirigami as Kirigami
import org.kde.ksvg as KSvg
import org.kde.layershell as LayerShell

import org.kde.plasma.workspace.osd

Window {
    id: root

    LayoutMirroring.enabled: Application.layoutDirection === Qt.RightToLeft
    LayoutMirroring.childrenInherit: true

    color: "transparent"
    flags: Qt.FramelessWindowHint | Qt.WindowDoesNotAcceptFocus | Qt.WindowStaysOnTopHint

    LayerShell.Window.anchors: LayerShell.Window.AnchorTop | LayerShell.Window.AnchorRight
    LayerShell.Window.layer: LayerShell.Window.LayerOverlay
    LayerShell.Window.screenConfiguration: LayerShell.Window.ScreenFromQWindow
    LayerShell.Window.margins.top: 48
    LayerShell.Window.margins.right: 48
    LayerShell.Window.exclusionZone: -1
    LayerShell.Window.keyboardInteractivity: LayerShell.Window.KeyboardInteractivityNone
    LayerShell.Window.scope: "osd"

    readonly property string primaryScreenName: "@PRIMARY_SCREEN@"

    function applyPrimaryScreen() {
        if (!primaryScreenName) return
        for (var i = 0; i < Qt.application.screens.length; i++) {
            if (Qt.application.screens[i].name === primaryScreenName) {
                if (screen !== Qt.application.screens[i]) {
                    screen = Qt.application.screens[i]
                }
                break
            }
        }
    }

    Component.onCompleted: applyPrimaryScreen()
    onScreenChanged: applyPrimaryScreen()
    onVisibleChanged: if (visible) applyPrimaryScreen()

    property alias timeout: osd.timeout
    property alias osdValue: osd.osdValue
    property alias osdMaxValue: osd.osdMaxValue
    property alias osdAdditionalText: osd.osdAdditionalText
    property alias icon: osd.icon
    property alias showingProgress: osd.showingProgress

    readonly property real leftPadding: background.margins.left
    readonly property real rightPadding: background.margins.right
    readonly property real topPadding: background.margins.top
    readonly property real bottomPadding: background.margins.bottom

    width: container.implicitWidth + leftPadding + rightPadding
    height: container.implicitHeight + topPadding + bottomPadding

    KSvg.FrameSvgItem {
        id: background
        anchors.fill: parent
        imagePath: "solid/dialogs/background"
    }

    Item {
        id: container
        anchors.fill: parent
        anchors.leftMargin: root.leftPadding
        anchors.rightMargin: root.rightPadding
        anchors.topMargin: root.topPadding
        anchors.bottomMargin: root.bottomPadding

        implicitWidth: osd.implicitHeight
        implicitHeight: Kirigami.Units.gridUnit * 11

        OsdItem {
            id: osd
            anchors.centerIn: parent
            width: parent.height
            height: parent.width
            rotation: -90
        }
    }
}
