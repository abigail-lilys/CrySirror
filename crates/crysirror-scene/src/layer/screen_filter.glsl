// SPDX-License-Identifier: MPL-2.0
// Screen filter. shape: the kind and the size of
// the picture; own: numbers of the kind; wave_list: waves. All places are in pixels.
varying vec2 vTextureCoord;
uniform sampler2D uSampler;
uniform vec4 shape;
uniform vec4 own;
uniform vec4 wave_list[20];

const float TURN = 6.283185307;

vec4 at(vec2 place) {
    vec2 size = shape.yz;
    return texture2D(uSampler, (clamp(floor(place), vec2(0.0), size - 1.0) + 0.5) / size);
}

// own: the direction, how far it spreads, and the farthest pixel that counts.
vec4 blur(vec2 place) {
    vec4 sum = vec4(0.0);
    float total = 0.0;
    for (int i = -34; i <= 34; i++) {
        float far = float(i);
        if (abs(far) <= own.w) {
            float weight = exp(-far * far / (2.0 * own.z * own.z));
            sum += at(place + own.xy * far) * weight;
            total += weight;
        }
    }
    return sum / total;
}

// How far a wave moves the edge at one of the marks along it.
float swing(vec4 wave, float mark) {
    return sin((wave.z + wave.w * (mark + 1.0)) / 65536.0 * TURN);
}

// Where the edge with this bit is, `part` of the way along it: it only goes outwards.
float edge(float bit, float part, float marks, float side) {
    float mark = part * (marks - 1.0);
    float low = min(floor(mark), marks - 2.0);
    float sum = 0.0;
    for (int i = 0; i < 20; i++) {
        if (float(i) < own.x) {
            vec4 wave = wave_list[i];
            if (mod(floor(wave.x / bit), 2.0) > 0.5) {
                float bent = mix(swing(wave, low), swing(wave, low + 1.0), mark - low);
                sum += wave.y * (bent + side);
            }
        }
    }
    return sum;
}

// Which part of the picture came to a place, found by coming nearer a few times.
vec4 waves(vec2 place) {
    vec2 size = shape.yz;
    vec2 part = place / size;
    for (int i = 0; i < 4; i++) {
        float left = edge(1.0, part.y, own.z, -1.0);
        float right = size.x + edge(2.0, part.y, own.z, 1.0);
        part.x = clamp((place.x - left) / (right - left), 0.0, 1.0);
        float top = edge(4.0, part.x, own.y, -1.0);
        float bottom = size.y + edge(8.0, part.x, own.y, 1.0);
        part.y = clamp((place.y - top) / (bottom - top), 0.0, 1.0);
    }
    return at(part * size);
}

void main() {
    vec2 place = floor(vTextureCoord * shape.yz) + 0.5;
    int kind = int(shape.x);
    if (kind == 0) {
        gl_FragColor = vec4(blur(place).rgb, 1.0);
    } else if (kind == 1) {
        gl_FragColor = vec4(at((floor(place / own.x) + 0.5) * own.x).rgb, 1.0);
    } else if (kind == 2) {
        gl_FragColor = vec4(waves(place).rgb, 1.0);
    } else {
        // For a mask: whether there is anything but black.
        vec3 color = at(place).rgb;
        gl_FragColor = vec4(max(color.r, max(color.g, color.b)) > 0.001 ? 1.0 : 0.0);
    }
}
