#version 440

layout(location = 0) in vec2 qt_TexCoord0;
layout(location = 0) out vec4 fragColor;

layout(std140, binding = 0) uniform buf {
    mat4 qt_Matrix;
    vec4 uColor;
    float qt_Opacity;
    float uTime;
    float uWidth;
    float uHeight;
    float uFontSize;
    float uSpeed;
    float uDensity;
    float uCrtStrength;
    float uGlitchRate;
    float uFlipAtlasY;
};

layout(binding = 1) uniform sampler2D glyphTex;

float hash11(float p) {
    p = fract(p * 0.1031);
    p *= p + 33.33;
    p *= p + p;
    return fract(p);
}

float hash21(vec2 p) {
    vec3 p3 = fract(vec3(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

struct StreamSample {
    float intensity;
    float isHead;
    float nearHead;
    float epoch;
    float streamSeed;
};

StreamSample evalDrop(float col, float row, int dropIdx, float densityScale) {
    StreamSample s;
    float seed = col * 23.17 + float(dropIdx) * 91.73 + 7.13;
    float h1 = hash11(seed + 1.17);
    float h2 = hash11(seed + 2.83);
    float h3 = hash11(seed + 4.49);
    float h4 = hash11(seed + 6.91);
    float h5 = hash11(seed + 9.37);

    float layerSpeedMul = (dropIdx == 0) ? 1.0 : 0.68;
    float speed = (6.5 + h1 * 15.0) * max(0.1, uSpeed) * layerSpeedMul;
    float trailLen = (dropIdx == 0) ? (14.0 + h2 * 28.0) : (10.0 + h2 * 20.0);
    float period = (trailLen + 8.0 + h3 * 28.0) * densityScale;

    float headPos = uTime * speed + h4 * period;
    float rel = headPos - row;
    float dist = mod(rel, period);
    float epoch = floor(rel / period);

    if (dist < trailLen) {
        float normDist = dist / trailLen;
        float fade = pow(clamp(1.0 - normDist, 0.0, 1.0), 1.60);
        float brightMul = (dropIdx == 0) ? (0.85 + 0.35 * h5) : (0.48 + 0.32 * h5);
        bool hasWhiteHead = (h5 > 0.14);
        s.intensity = fade * brightMul;
        s.isHead = hasWhiteHead ? (1.0 - smoothstep(0.0, 1.25, dist)) : 0.0;
        s.nearHead = 1.0 - smoothstep(0.3, 4.5, dist);
        s.epoch = epoch;
        s.streamSeed = seed;
    } else {
        s.intensity = 0.0;
        s.isHead = 0.0;
        s.nearHead = 0.0;
        s.epoch = 0.0;
        s.streamSeed = seed;
    }
    return s;
}

void main() {
    vec2 res = vec2(max(1.0, uWidth), max(1.0, uHeight));
    vec2 pixelPos = qt_TexCoord0 * res;

    // Movie-accurate tight Matrix character grid proportions
    float cellW = max(10.0, uFontSize * 0.92);
    float cellH = max(11.0, uFontSize * 1.06);
    vec2 gridCoord = pixelPos / vec2(cellW, cellH);
    vec2 cellId = floor(gridCoord);
    vec2 cellUV = fract(gridCoord);

    float densityScale = mix(3.0, 0.92, clamp(uDensity, 0.1, 1.0));

    StreamSample d0 = evalDrop(cellId.x, cellId.y, 0, densityScale);
    StreamSample d1 = evalDrop(cellId.x, cellId.y, 1, densityScale * 1.12);

    StreamSample dom = (d0.intensity >= d1.intensity) ? d0 : d1;
    float combinedIntensity = clamp(max(d0.intensity, d1.intensity) + min(d0.intensity, d1.intensity) * 0.65, 0.0, 1.35);

    vec3 baseCol = uColor.rgb;
    vec3 finalCol = vec3(0.0);

    if (combinedIntensity > 0.002) {
        float cellRand = hash21(cellId + vec2(dom.epoch * 13.7, dom.streamSeed * 0.31));
        float glitchProb = hash21(cellId * 1.73 + 19.1);
        float mirrorRand = hash21(cellId * 3.11 + dom.epoch * 5.7);

        float glyphSeed = cellRand;
        if (dom.isHead > 0.45) {
            float headTick = floor(uTime * 18.0 + cellId.x * 2.3);
            glyphSeed = hash21(cellId + vec2(headTick, dom.epoch));
        } else if (glitchProb < 0.18 && uGlitchRate > 0.01) {
            float rate = (1.5 + glitchProb * 24.0) * uGlitchRate;
            float tick = floor(uTime * rate + cellRand * 10.0);
            glyphSeed = hash21(cellId + vec2(tick * 3.7, dom.epoch));
        }

        float glyphIdx = floor(glyphSeed * 64.0);
        vec2 tileId = vec2(mod(glyphIdx, 8.0), floor(glyphIdx / 8.0));

        // Map cell [0..1] into inner [0.12..0.88] of the 64x64 atlas tile so halos never clip or bleed across tile borders
        vec2 localUV = mix(vec2(0.12), vec2(0.88), cellUV);
        if (mirrorRand > 0.52) {
            localUV.x = 1.0 - localUV.x;
        }
        if (uFlipAtlasY > 0.5) {
            localUV.y = 1.0 - localUV.y;
        }

        vec2 atlasUV = (tileId + localUV) / 8.0;
        vec4 texSample = texture(glyphTex, atlasUV);
        float core = texSample.r;
        float halo = texSample.g;

        float isHead = max(d0.isHead, d1.isHead * 0.85);
        float nearHead = max(d0.nearHead, d1.nearHead * 0.75);

        float shimmer = 0.90 + 0.10 * sin(uTime * (3.5 + cellRand * 6.0) + cellRand * 6.28318);

        vec3 headWhite = mix(baseCol, vec3(0.92, 1.0, 0.95), 0.88);
        vec3 brightHeadGreen = mix(baseCol, vec3(0.55, 1.0, 0.68), 0.35);
        vec3 deepEmerald = baseCol * vec3(0.10, 0.52, 0.16);

        vec3 bodyTint = mix(deepEmerald, baseCol, clamp(combinedIntensity * 1.4, 0.0, 1.0));
        bodyTint = mix(bodyTint, brightHeadGreen, nearHead * 0.65);
        vec3 glyphTint = mix(bodyTint, headWhite, isHead);

        float coreStrength = core * (combinedIntensity + 0.35 * isHead) * shimmer;
        float glowStrength = halo * (0.45 * combinedIntensity + 1.15 * isHead + 0.48 * nearHead);

        finalCol = glyphTint * coreStrength
                 + baseCol * glowStrength
                 + headWhite * (halo * 0.42 * isHead);
    }

    if (uCrtStrength > 0.001) {
        vec2 vigUV = qt_TexCoord0 * 2.0 - 1.0;
        float vig = clamp(1.0 - dot(vigUV * vec2(0.55, 0.65), vigUV * vec2(0.55, 0.65)) * 0.58 * uCrtStrength, 0.22, 1.0);

        float sweepPos = fract(qt_TexCoord0.y - uTime * 0.06);
        float beam = exp(-pow((sweepPos - 0.5) * 9.0, 2.0)) * 0.012 * uCrtStrength;
        vec3 crtFloor = baseCol * (0.010 * uCrtStrength + beam);

        finalCol = (finalCol + crtFloor) * vig;

        float scanline = 1.0 - (0.18 * uCrtStrength) * (0.5 - 0.5 * cos(pixelPos.y * 3.14159265));
        finalCol *= scanline;
    }

    finalCol = 1.0 - exp(-finalCol * 1.30);

    fragColor = vec4(finalCol, 1.0) * qt_Opacity;
}
