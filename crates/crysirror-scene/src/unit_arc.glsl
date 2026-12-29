// SPDX-License-Identifier: MPL-2.0
// Textured fill between two unit circles: `arc.xy` is the position in the
// outer circle's space (kept inside), `arc.zw` in the inner circle's space
// (kept outside), each with one pixel of antialiasing.
uniform sampler2D atlas;
varying vec2 fillUv;
varying vec4 fillTint;
varying vec4 arc;
void main() {
    vec4 color = texture2D(atlas, fillUv) * fillTint;
    float outer = length(arc.xy);
    float inner = length(arc.zw);
    float kept = clamp((1.0 - outer) / max(fwidth(outer), 0.00001) + 0.5, 0.0, 1.0);
    kept *= clamp((inner - 1.0) / max(fwidth(inner), 0.00001) + 0.5, 0.0, 1.0);
    gl_FragColor = vec4(color.rgb, color.a * kept);
}
