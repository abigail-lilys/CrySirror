// SPDX-License-Identifier: MPL-2.0
// A layer program samples premultiplied, gamma-encoded texels.
varying vec2 vTextureCoord;
uniform sampler2D uSampler;
uniform vec4 weights;
uniform vec4 gains;
uniform vec4 offsets;
uniform vec4 powers;
uniform vec4 colorMix;
uniform vec4 channelGain;

vec4 applyTone(vec4 src, vec3 rgb) {
    vec3 adjusted = rgb;
    if (channelGain.w > 0.0) {
        vec3 indices = floor(clamp(rgb, 0.0, 1.0) * 255.0 + 0.0001);
        adjusted = floor(min(indices * channelGain.rgb, vec3(255.0))) / 255.0;
    }
    adjusted = mix(adjusted, colorMix.rgb, colorMix.a);
    float y = dot(adjusted, weights.rgb);
    vec3 base = max(vec3(0.0), y * gains.rgb + offsets.rgb);
    vec3 tone = pow(base, powers.rgb);
    return vec4(mix(adjusted, tone, weights.a) * src.a, src.a);
}
