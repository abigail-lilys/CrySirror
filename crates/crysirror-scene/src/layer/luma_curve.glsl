// SPDX-License-Identifier: MPL-2.0
uniform sampler2D curveTable;

void main() {
    vec4 src = texture2D(uSampler, vTextureCoord);
    vec3 rgb = clamp(src.rgb / max(src.a, 0.000001), 0.0, 1.0);
    // Snap to texel centers. Compensate only for round-off at byte edges.
    vec3 uv = (floor(rgb * 255.0 + 0.0001) + 0.5) / 256.0;
    vec3 mapped = vec3(texture2D(curveTable, vec2(uv.r, 0.5)).r,
                       texture2D(curveTable, vec2(uv.g, 0.5)).g,
                       texture2D(curveTable, vec2(uv.b, 0.5)).b);
    gl_FragColor = applyTone(src, mapped);
}
