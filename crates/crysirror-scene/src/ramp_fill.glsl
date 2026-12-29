// SPDX-License-Identifier: MPL-2.0
// Linear and radial colour ramps from a strip of an atlas, between the same
// two unit circles as `unit_arc.glsl`. Linear ramps run along u; radial ones
// fill the circle in the unit square, starting from its focus.
uniform sampler2D atlas;
uniform vec4 shape; // radial, address mode (wrap, clamp, mirror), focus
uniform vec4 strip; // origin and extent of the strip in the atlas
varying vec2 rampUv;
varying vec4 rampTint;
varying vec4 arc;
void main() {
    vec2 uv = rampUv;
    if (shape.x > 0.5) {
        vec2 p = (uv - 0.5) * 2.0;
        vec2 ray = p - shape.zw;
        float reach = max(length(ray), 0.00001);
        vec2 along = ray / reach;
        float b = dot(shape.zw, along);
        float edge = -b + sqrt(max(b * b + 1.0 - dot(shape.zw, shape.zw), 0.0));
        uv = vec2(reach / max(edge, 0.00001), 0.0);
    }
    if (shape.y < 0.5) {
        uv.x = fract(uv.x);
    } else if (shape.y < 1.5) {
        uv.x = clamp(uv.x, 0.0, 1.0);
    } else {
        uv.x = 1.0 - abs(fract(uv.x * 0.5) * 2.0 - 1.0);
    }
    vec4 color = texture2D(atlas, strip.xy + uv * strip.zw) * rampTint;
    float outer = length(arc.xy);
    float inner = length(arc.zw);
    float kept = clamp((1.0 - outer) / max(fwidth(outer), 0.00001) + 0.5, 0.0, 1.0);
    kept *= clamp((inner - 1.0) / max(fwidth(inner), 0.00001) + 0.5, 0.0, 1.0);
    gl_FragColor = vec4(color.rgb, color.a * kept);
}
