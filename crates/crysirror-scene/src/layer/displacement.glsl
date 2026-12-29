// SPDX-License-Identifier: MPL-2.0
// Pixel displacement of a picture. a: the kind and the size of the picture;
// b: numbers of the kind. All places are in pixels.
varying vec2 vTextureCoord;
uniform sampler2D uSampler;
uniform vec4 a;
uniform vec4 b;

const float TURN = 6.283185307;

vec4 at(vec2 place) {
    vec2 size = a.yz;
    return texture2D(uSampler, (clamp(place, vec2(0.0), size - 1.0) + 0.5) / size);
}

// Drops the fraction.
float whole(float value) {
    return sign(value) * floor(abs(value));
}

// Numbers that look random, 0 to 1.
float chance(vec2 seed) {
    vec3 one = fract(vec3(seed.xyx) * 0.1031);
    one += dot(one, one.yzx + 33.33);
    return fract((one.x + one.y) * one.z);
}

// Water: the picture lies on eight by eight cells whose corners swim.
float swim(float part, float phase, bool upright) {
    float cell = floor(part * 8.0) / 8.0;
    float rest = part * 8.0 - floor(part * 8.0);
    float one = (cell + phase) * TURN;
    float next = (cell + 0.125 + phase) * TURN;
    float still = phase * TURN;
    if (upright) {
        return mix(sin(one), sin(next), rest) - sin(still);
    }
    return mix(cos(one), cos(next), rest) - cos(still);
}

// Rings that run from the middle and grow with time.
float ring(vec2 place, float time) {
    vec2 far = floor(place / 4.0) * 4.0 - a.yz / 2.0;
    float phase = mod(floor(length(far)) * 2.0 - time * 4.0, 128.0);
    return whole((127.0 * sin(phase / 128.0 * TURN) - 1.0) * (time + 1.0) / 512.0);
}

// The lens, straight: along each side five stretches get longer and shorter by turns.
float stretch(float place, float centre, float size, float pull) {
    float left = 0.0;
    float from = 0.0;
    for (int i = 0; i < 5; i++) {
        float right = centre / 5.0;
        float to = right + pull;
        if (i == 1) { right = centre * 0.8; to = right - pull; }
        if (i == 2) { right = centre + (size - centre) / 5.0; to = right + pull; }
        if (i == 3) { right = centre + (size - centre) * 0.8; to = right - pull; }
        if (i == 4) { right = size; to = size; }
        if (place < to || i == 4) {
            return left + (place - from) / max(to - from, 1.0) * (right - left);
        }
        left = right;
        from = to;
    }
    return place;
}

// The lens, round. How far a corner of its net goes outwards or inwards: `own` and
// `other` count from the middle, on this axis and on the other one.
float corner(float own, float other) {
    if (own > 2.0) { return 0.0; }
    if (own > 1.0) { return other < 1.0 ? 0.5 : (other < 2.0 ? 1.0 : 2.0); }
    return other < 1.0 ? -1.0 : (other < 2.0 ? 0.5 : 1.0);
}

// Where a place lies in the net: 0 to 5.
float knot(float place, float centre, float size) {
    float rest = size - centre;
    if (place < centre * 0.2) { return place / max(centre * 0.2, 1.0); }
    if (place < centre * 0.8) { return 1.0 + (place - centre * 0.2) / (centre * 0.6); }
    if (place < centre + rest * 0.2) {
        return 2.0 + (place - centre * 0.8) / (centre * 0.2 + rest * 0.2);
    }
    if (place < centre + rest * 0.8) {
        return 3.0 + (place - centre - rest * 0.2) / (rest * 0.6);
    }
    return 4.0 + (place - centre - rest * 0.8) / max(rest * 0.2, 1.0);
}

vec2 pull(vec2 corners) {
    vec2 far = abs(corners - 2.5);
    vec2 side = sign(2.5 - corners);
    return side * vec2(corner(far.x, far.y), corner(far.y, far.x));
}

vec2 round_lens(vec2 place) {
    vec2 here = vec2(knot(place.x, b.x, a.y), knot(place.y, b.y, a.z));
    here = clamp(here, vec2(0.0), vec2(4.999));
    vec2 low = floor(here);
    vec2 rest = here - low;
    vec2 above = mix(pull(low), pull(low + vec2(1.0, 0.0)), rest.x);
    vec2 below = mix(pull(low + vec2(0.0, 1.0)), pull(low + vec2(1.0)), rest.x);
    return mix(above, below, rest.y) * b.z;
}

// Drops that fall into the picture, each with a ring around it.
vec2 drops(vec2 place, float time) {
    vec2 slope = vec2(0.0);
    for (int i = 0; i < 44; i++) {
        float start = float(i) * 3.0;
        float age = time - start;
        if (age >= 0.0) {
            vec2 seed = vec2(start + 1.0, b.y + 7.0);
            vec2 middle = vec2(chance(seed), chance(seed.yx + 3.0)) * a.yz;
            float size = 4.0 + 20.0 * chance(seed + 11.0);
            vec2 far = place - middle;
            float near = length(far);
            float off = (near - age * 2.0) / size;
            float fade = 1.0 / sqrt(1.0 + age / 8.0);
            if (abs(off) < 2.0) {
                float bent = sin(off * TURN / 4.0) * (1.0 - abs(off) / 2.0);
                slope += far / max(near, 1.0) * bent * fade;
            }
        }
    }
    return slope * 24.0;
}

void main() {
    vec2 size = a.yz;
    vec2 place = floor(vTextureCoord * size);
    int kind = int(a.x);
    if (kind == 0) {
        float row = place.y + whole(sin((place.y / 256.0 + b.y) * TURN) * b.x);
        bool there = row >= 0.0 && row < size.y;
        gl_FragColor = there ? at(vec2(place.x, row)) : vec4(0.0, 0.0, 0.0, 1.0);
    } else if (kind == 1) {
        vec2 part = place / size;
        vec2 far = vec2(swim(part.x, b.y, false), swim(part.y, b.y, true));
        gl_FragColor = at(place + far * vec2(40.0, 30.0) * b.x);
    } else if (kind == 2) {
        // Up and down it looks at the wrong place, as the original does.
        float across = place.x + ring(place, b.x);
        float down = place.y + ring(vec2(place.y), b.x);
        gl_FragColor = at(vec2(mod(across, size.x), clamp(down, 1.0, size.y - 2.0)));
    } else if (kind == 3) {
        float across = place.x;
        across += whole(b.x * sin((floor(place.y * 480.0 / size.y) / 256.0 + b.y) * TURN));
        gl_FragColor = at(vec2(mod(across, size.x), place.y));
    } else if (kind == 4) {
        gl_FragColor = chance(place + b.y * 17.0) < b.x ? at(place) : vec4(0.0);
    } else if (kind == 5) {
        // Two copies part to both sides; the lower one is whole where the other is.
        float x = floor(b.x * size.x);
        float right = place.x >= x ? 0.5 : 0.0;
        float left = 0.0;
        if (place.x < size.x - x) { left = place.x < x ? 0.5 : 1.0; }
        vec4 one = at(place + vec2(x, 0.0)) * left;
        gl_FragColor = one * (1.0 - right) + at(place - vec2(x, 0.0)) * right;
    } else if (kind == 6) {
        float across = stretch(place.x, b.x, size.x, b.z);
        float down = stretch(place.y, b.y, size.y, b.w);
        gl_FragColor = at(floor(vec2(across, down)));
    } else if (kind == 7) {
        vec2 from = place;
        for (int i = 0; i < 6; i++) {
            from = clamp(place - round_lens(from), vec2(0.0), size - 1.0);
        }
        gl_FragColor = at(floor(from));
    } else if (kind == 8) {
        gl_FragColor = at(floor(place + drops(place, b.x)));
    } else {
        gl_FragColor = at((floor(place / b.x) + 0.5) * b.x);
    }
}
