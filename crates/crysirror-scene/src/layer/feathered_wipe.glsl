// SPDX-License-Identifier: MPL-2.0
varying vec2 vTextureCoord;
uniform sampler2D uSampler;
uniform vec4 direction;
uniform vec4 ramp;

void main() {
    float pos = dot(vTextureCoord, direction.xy);
    if (direction.x + direction.y < 0.0) pos = 1.0 + pos;
    float pixel = clamp(floor(pos * direction.z), 0.0, direction.z - 1.0);
    float distanceFromStart = max(0.0, pixel - ramp.x);
    float alpha = max(0.0, ramp.y - floor(255.0 * distanceFromStart / direction.w));
    gl_FragColor = texture2D(uSampler, vTextureCoord) * (alpha / 255.0);
}
