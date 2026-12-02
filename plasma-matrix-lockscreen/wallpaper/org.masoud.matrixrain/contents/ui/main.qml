import QtQuick
import org.kde.plasma.plasmoid

WallpaperItem {
    id: root

    accentColor: root.configuration.Color || "#00ff41"

    Rectangle {
        anchors.fill: parent
        color: "#000000"

        // Pre-rendered 8x8 Full-Width Katakana + Matrix Glyph Atlas (R = crisp glyph, G = soft phosphor bloom)
        Canvas {
            id: glyphCanvas
            width: 512
            height: 512
            renderTarget: Canvas.Image

            readonly property var glyphs: [
                "ア", "イ", "ウ", "エ", "オ", "カ", "キ", "ク",
                "ケ", "コ", "サ", "シ", "ス", "セ", "ソ", "タ",
                "チ", "ツ", "テ", "ト", "ナ", "ニ", "ヌ", "ネ",
                "ノ", "ハ", "ヒ", "フ", "ヘ", "ホ", "マ", "ミ",
                "ム", "メ", "モ", "ヤ", "ユ", "ヨ", "ラ", "リ",
                "ル", "レ", "ロ", "ワ", "ン", "0", "1", "2",
                "3", "4", "5", "7", "8", "9", "Z", ":",
                "・", "=", "*", "+", "-", "<", ">", "¦"
            ]

            onPaint: {
                const ctx = getContext("2d");
                ctx.globalCompositeOperation = "source-over";
                ctx.fillStyle = "#000000";
                ctx.fillRect(0, 0, width, height);

                ctx.textAlign = "center";
                ctx.textBaseline = "middle";
                ctx.font = "bold 32px 'Noto Sans CJK JP', 'Hack Nerd Font Mono', monospace";
                ctx.globalCompositeOperation = "lighter";

                const tile = 64;
                const rings = [
                    { r: 5.0, n: 12, a: 0.036 },
                    { r: 2.8, n: 8,  a: 0.065 },
                    { r: 1.3, n: 6,  a: 0.095 }
                ];

                for (let i = 0; i < 64; ++i) {
                    const ch = glyphs[i % glyphs.length];
                    const cx = (i % 8) * tile + tile * 0.5;
                    const cy = Math.floor(i / 8) * tile + tile * 0.5;

                    // Phosphor bloom into Green channel (stays well within inner [8..56] px of the 64x64 tile)
                    for (let k = 0; k < rings.length; ++k) {
                        const ring = rings[k];
                        ctx.fillStyle = "rgba(0, 255, 0, " + ring.a + ")";
                        for (let s = 0; s < ring.n; ++s) {
                            const ang = (s / ring.n) * Math.PI * 2.0;
                            ctx.fillText(ch, cx + Math.cos(ang) * ring.r, cy + Math.sin(ang) * ring.r);
                        }
                    }
                    ctx.fillStyle = "rgba(0, 255, 0, 0.26)";
                    ctx.fillText(ch, cx, cy);

                    // Crisp glyph core into Red channel
                    ctx.fillStyle = "#ff0000";
                    ctx.fillText(ch, cx, cy);
                }
            }

            Component.onCompleted: requestPaint()
        }

        ShaderEffectSource {
            id: glyphTexture
            sourceItem: glyphCanvas
            hideSource: true
            live: true
            smooth: true
            mipmap: false
        }

        FrameAnimation {
            id: clockAnim
            running: root.visible
            property real elapsed: 42.0
            onTriggered: {
                elapsed += Math.min(frameTime, 0.1);
            }
        }

        ShaderEffect {
            id: matrixShader
            anchors.fill: parent

            property color uColor: root.configuration.Color !== undefined ? root.configuration.Color : "#00ff41"
            property real uTime: clockAnim.elapsed
            property real uWidth: width
            property real uHeight: height
            property real uFontSize: root.configuration.FontSize !== undefined ? root.configuration.FontSize : 20
            property real uSpeed: root.configuration.Speed !== undefined ? root.configuration.Speed : 1.0
            property real uDensity: root.configuration.Density !== undefined ? root.configuration.Density : 0.88
            property real uCrtStrength: root.configuration.CrtStrength !== undefined ? root.configuration.CrtStrength : 0.55
            property real uGlitchRate: root.configuration.GlitchRate !== undefined ? root.configuration.GlitchRate : 1.0
            property real uFlipAtlasY: 0.0
            property var glyphTex: glyphTexture

            fragmentShader: Qt.resolvedUrl("shaders/matrix.frag.qsb")
        }
    }
}
