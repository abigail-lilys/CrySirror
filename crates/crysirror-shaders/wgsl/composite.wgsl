@group(0) @binding(0) var before: texture_2d<f32>;
@group(0) @binding(1) var after: texture_2d<f32>;
struct Params {
    // x progress; y vague (glitch: packed 0xRRGGBB tint or -1);
    // z 0=crossfade/1=rule/2=blur/3=dim/4=glitch/5=zoom fade/6=scroll/
    // 7=scanline program (the rule slot holds its integer table).
    // w=dim phase or glitch block; zoom fade uses y/w as inverse scales.
    a: vec4<f32>,
    // Scroll uses y for edge + 4 * stationary input, w for integer displacement.
    // Destination root rect in canvas pixels [x, y, w, h].
    rect: vec4<f32>,
}
@group(0) @binding(2) var<uniform> params: Params;
@group(0) @binding(3) var rule: texture_2d<f32>;
@vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}
fn gamma(c: vec3<f32>) -> vec3<f32> {
    let x=clamp(c,vec3<f32>(0.0),vec3<f32>(1.0));
    return select(1.055*pow(x,vec3<f32>(1.0/2.4))-0.055,x*12.92,x<=vec3<f32>(0.0031308));
}
fn linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c+0.055)/1.055,vec3<f32>(2.4)),c/12.92,c<=vec3<f32>(0.04045));
}
// KiriKiri universal transition weight of the new image (krkrz fd5c4baa
// TVPInitUnivTransBlendTable): phase = progress*(255+vague), table value
// 255 below phase-vague, 0 at/above phase, linear between; blend uses /256.
fn rule_weight(pos: vec2<f32>) -> f32 {
    let progress = params.a.x;
    if (progress >= 1.0) { return 1.0; }
    let uv = (pos - params.rect.xy) / params.rect.zw;
    if (any(uv < vec2<f32>(0.0)) || any(uv >= vec2<f32>(1.0))) { return progress; }
    let dims = vec2<f32>(textureDimensions(rule));
    var rp = vec2<i32>(clamp(floor(uv * dims), vec2<f32>(0.0), dims - 1.0));
    if(params.a.z>2.5) {rp=vec2<i32>(clamp(floor(pos),vec2<f32>(0.),dims-1.));}
    // Rule textures are sRGB-decoded on load; recover the stored 8-bit level.
    let value=textureLoad(rule,rp,0).rgb;
    let g = gamma(value);
    var level = floor((g.r + g.g + g.b) / 3.0 * 255.0 + 0.5);
    if(params.a.z>2.5) { level=floor(value.r*255.+0.5); }
    let vague = params.a.y;
    var phasemax = floor(progress * (255.0 + vague));
    if(params.a.z>2.5) { phasemax=params.a.w; }
    let phase = phasemax - vague;
    var t = 0.0;
    if (level < phase) {
        t = 255.0;
    } else if (level < phasemax) {
        t = clamp(255.0 - floor((level - phase) * 255.0 / vague), 0.0, 255.0);
    }
    return t / 256.0;
}
// GlitchEffect frame (crysirror-image layer_ex::GlitchFrame): the rule slot
// holds 24-bit biased offsets, rows 3v..3v+2 per block column (x shift with
// the new-input flag in alpha, y shift, channel split). Reads clamp to the
// root rectangle's linear pixel span, as the native copy does.
fn glitch_value(x: i32, y: i32) -> f32 {
    let t = floor(textureLoad(rule, vec2<i32>(x, y), 0) * 255.0 + 0.5);
    return t.r + t.g * 256.0 + t.b * 65536.0 - 8388608.0;
}
fn glitch_bytes(p: vec4<f32>) -> vec4<f32> {
    let rgb = gamma(p.rgb / max(p.a, 0.000001));
    return vec4<f32>(floor(rgb * 255.0 + 0.5), floor(p.a * 255.0 + 0.5));
}
fn glitch_source(index: i32, width: i32, use_new: bool) -> vec4<f32> {
    let p = vec2<i32>(params.rect.xy) + vec2<i32>(index % width, index / width);
    return glitch_bytes(select(textureLoad(before, p, 0), textureLoad(after, p, 0), use_new));
}
fn glitch(pos: vec2<f32>, a: vec4<f32>) -> vec4<f32> {
    let size = vec2<i32>(params.rect.zw);
    let local = vec2<i32>(floor(pos - params.rect.xy));
    if (any(local < vec2<i32>(0)) || any(local >= size)) {
        return vec4<f32>(a.rgb / max(a.a, 0.000001), a.a);
    }
    let block = max(i32(params.a.w), 1);
    let bx = local.x / block;
    let u = bx * block;
    let k = local.x - u;
    let len = min(block, size.x - u);
    let row = local.y * 3;
    let ox = i32(glitch_value(bx, row));
    let oy = i32(glitch_value(bx, row + 1));
    let c = glitch_value(bx, row + 2);
    let use_new = textureLoad(rule, vec2<i32>(bx, row), 0).a > 0.5;
    let hi = max(size.x * size.y - len, 0);
    let base = (local.y + oy) * size.x + u + ox;
    let split = i32(c) * 4;
    let centre = glitch_source(clamp(base, 0, hi) + k, size.x, use_new);
    let minus = glitch_source(clamp(base - split, 0, hi) + k, size.x, use_new);
    let plus = glitch_source(clamp(base + split, 0, hi) + k, size.x, use_new);
    // Native BGRA picks by split & 3 (two's complement), as RGB.
    let m = c - 4.0 * floor(c / 4.0);
    var rgb = centre.rgb;
    if (c != 0.0) {
        if (m < 0.5) {
            rgb = vec3<f32>(plus.r, centre.g, minus.b);
        } else if (m < 1.5) {
            rgb = vec3<f32>(plus.b, centre.g, minus.r);
        } else if (m < 2.5) {
            rgb = vec3<f32>(plus.r, centre.b, minus.g);
        } else {
            rgb = vec3<f32>(plus.g, centre.r, minus.b);
        }
    }
    let tint = params.a.y;
    if (tint >= 0.0) {
        let r = floor(tint / 65536.0);
        let g = floor((tint - r * 65536.0) / 256.0);
        let b = tint - r * 65536.0 - g * 256.0;
        rgb = clamp(rgb + 2.0 * (vec3<f32>(r, g, b) - 128.0), vec3<f32>(0.0), vec3<f32>(255.0));
    }
    return vec4<f32>(linear(rgb / 255.0), centre.a / 255.0);
}
fn zoom_pixel(pos: vec2<f32>, scale: f32) -> vec2<i32> {
    let centre = params.rect.zw * 0.5;
    let local = floor(pos) - params.rect.xy;
    return vec2<i32>(params.rect.xy + clamp(floor(centre + (local - centre) * scale),
        vec2<f32>(0.0), params.rect.zw - 1.0));
}
fn zoom_fade(pos: vec2<f32>, a: vec4<f32>, b: vec4<f32>) -> vec4<f32> {
    let t = params.a.x;
    if t <= 0.0 { return vec4<f32>(a.rgb / max(a.a, 0.000001), a.a); }
    if t >= 1.0 { return vec4<f32>(b.rgb / max(b.a, 0.000001), b.a); }
    let local = floor(pos) - params.rect.xy;
    if any(local < vec2<f32>(0.0)) || any(local >= params.rect.zw) {
        return vec4<f32>(a.rgb / max(a.a, 0.000001), a.a);
    }
    let outgoing = glitch_bytes(textureLoad(before, zoom_pixel(pos, params.a.y), 0));
    let incoming = glitch_bytes(textureLoad(after, zoom_pixel(pos, params.a.w), 0));
    let step = round(t * 255.0);
    var pixel = outgoing + floor((incoming - outgoing) * (step / 256.0));
    if incoming.a == 0.0 {
        pixel = vec4<f32>(outgoing.rgb, floor(outgoing.a * (255.0 - step) / 256.0));
    } else if outgoing.a == 0.0 {
        pixel = vec4<f32>(incoming.rgb, floor(incoming.a * step / 256.0));
    }
    return vec4<f32>(linear(pixel.rgb / 255.0), pixel.a / 255.0);
}
fn scroll(pos: vec2<f32>) -> vec4<f32> {
    let pixel = vec2<i32>(floor(pos));
    let local = pixel - vec2<i32>(params.rect.xy);
    let size = vec2<i32>(round(params.rect.zw));
    let config = i32(params.a.y);
    let edge = config % 4;
    let fixed = config / 4;
    let axis = select(vec2<i32>(1, 0), vec2<i32>(0, 1), edge % 2 == 1);
    let length = dot(axis, size);
    let step = select(0, i32(params.a.w), params.a.x > 0.0);
    let sign = select(1, -1, edge >= 2);
    let coordinate = dot(axis, local);
    let incoming = select((coordinate < step), (coordinate >= length - step), (sign < 0));
    var color: vec4<f32>;
    if any(local < vec2<i32>(0)) || any(local >= size) {
        color = textureLoad(before, pixel, 0);
    } else if incoming {
        let offset = select(sign * (step - length), 0, fixed == 2);
        color = textureLoad(after, pixel - axis * offset, 0);
    } else {
        let offset = select(sign * step, 0, fixed == 1);
        color = textureLoad(before, pixel - axis * offset, 0);
    }
    return vec4<f32>(color.rgb / max(color.a, 0.000001), color.a);
}

// Scanline programs (crysirror-image scanline_transition): the rule slot is
// an RGBA8 table, one little-endian word per texel, row 0 the header. All
// pixel arithmetic is the native 32-bit integer code on ARGB words.
fn sw(x: i32, y: i32) -> i32 {
    let b = vec4<u32>(round(textureLoad(rule, vec2<i32>(x, y), 0) * 255.0));
    return bitcast<i32>(b.r | (b.g << 8u) | (b.b << 16u) | (b.a << 24u));
}
fn sh(i: i32) -> i32 { return sw(i, 0); }
fn sdata(i: i32) -> i32 {
    let w = i32(textureDimensions(rule).x);
    return sw(i % w, 1 + i / w);
}
fn sargb(p: vec4<f32>) -> u32 {
    let b = vec4<u32>(glitch_bytes(p));
    return (b.a << 24u) | (b.r << 16u) | (b.g << 8u) | b.b;
}
fn ssrc(new_input: bool, x: i32, y: i32) -> u32 {
    let size = vec2<i32>(round(params.rect.zw));
    let p = vec2<i32>(params.rect.xy) + clamp(vec2<i32>(x, y), vec2<i32>(0), size - 1);
    return sargb(select(textureLoad(before, p, 0), textureLoad(after, p, 0), new_input));
}
fn sout(c: u32) -> vec4<f32> {
    let rgb = vec3<f32>(f32((c >> 16u) & 255u), f32((c >> 8u) & 255u), f32(c & 255u));
    return vec4<f32>(linear(rgb / 255.0), f32(c >> 24u) / 255.0);
}
fn blend_argb(a: u32, b: u32, opa: u32) -> u32 {
    var r = 0u;
    for (var k = 0u; k < 24u; k += 8u) {
        let m = 255u << k;
        let t = a & m;
        r |= m & (t + (((b & m) - t) * opa >> 8u));
    }
    let t = a >> 24u;
    return r | (((t + (((b >> 24u) - t) * opa >> 8u)) & 255u) << 24u);
}
fn blend_opaque(s1: u32, s2: u32, opa: u32) -> u32 {
    var lo = s1 & 0xff00ffu;
    lo = (lo + (((s2 & 0xff00ffu) - lo) * opa >> 8u)) & 0xff00ffu;
    let g1 = s1 & 0xff00u;
    let g = (g1 + (((s2 & 0xff00u) - g1) * opa >> 8u)) & 0xff00u;
    let a1 = s1 >> 24u;
    let a = (a1 + (((s2 >> 24u) - a1) * opa >> 8u)) & 255u;
    return lo | g | (a << 24u);
}
fn opacity_on_opacity(source: u32, dest: u32) -> u32 {
    if dest == 0u { return 255u; }
    let at = f32(dest) / 255.0;
    let bt = f32(source) / 255.0;
    var c = bt / at;
    c = c / (1.0 - bt + c);
    return min(u32(c * 255.0), 255u);
}
fn blend_alpha(s1: u32, s2: u32, opa: u32) -> u32 {
    let o = select(opa, opa + 1u, opa > 127u);
    let io = select(256u - opa, 255u - opa, opa > 127u);
    let a1 = s1 >> 24u;
    let a2 = s2 >> 24u;
    let addr = ((a2 * o) & 0xff00u) + ((a1 * io) >> 8u);
    let alpha = opacity_on_opacity(addr >> 8u, addr & 255u);
    var lo = s1 & 0xff00ffu;
    lo = (lo + (((s2 & 0xff00ffu) - lo) * alpha >> 8u)) & 0xff00ffu;
    lo |= (a1 + ((a2 - a1) * o >> 8u)) << 24u;
    let g1 = s1 & 0xff00u;
    return lo | ((g1 + (((s2 & 0xff00u) - g1) * alpha >> 8u)) & 0xff00u);
}
fn layer_blend(mode: i32, s1: u32, s2: u32, opa: u32) -> u32 {
    if mode == 1 { return blend_alpha(s1, s2, opa); }
    if mode == 2 { return blend_argb(s1, s2, opa); }
    return blend_opaque(s1, s2, opa);
}
const TURN_GLOSS = array<u32, 13>(0u, 0u, 0u, 0u, 16u, 48u, 80u, 128u, 192u, 128u, 80u, 48u, 16u);
fn scanline_pixel(x: i32, y: i32) -> u32 {
    let w = sh(14);
    let h = sh(15);
    let ratio = u32(sh(1));
    let bg = bitcast<u32>(sh(2));
    if sh(9) != 0 { return ssrc(true, x, y); }
    let kind = sh(0);
    if kind == 1 {
        let n = sw(0, y + 1);
        for (var i = 0; i < n; i++) {
            let l = sw(1 + 3 * i, y + 1);
            let r = sw(2 + 3 * i, y + 1);
            let ty = sw(3 + 3 * i, y + 1);
            if l == r || x < l || x >= r { continue; }
            if ty == 0 { return bg; }
            let base = select(16, 21, ty == 2);
            let k = x - sw(base, y + 1);
            let sx = (sw(base + 1, y + 1) + k * sw(base + 3, y + 1)) >> 16u;
            let sy = (sw(base + 2, y + 1) + k * sw(base + 4, y + 1)) >> 16u;
            if ty == 1 { return ssrc(false, sx, sy); }
            if ty == 2 { return ssrc(true, sx, sy); }
            return layer_blend(sh(3), ssrc(false, sx, sy), ssrc(true, sx, sy), ratio);
        }
        return bg;
    }
    if kind == 2 {
        let bs = sh(4);
        let mx = clamp((x - sh(5)) / bs * bs + sh(5) + bs / 2, 0, w - 1);
        let my = clamp((y - sh(6)) / bs * bs + sh(6) + bs / 2, 0, h - 1);
        return blend_argb(ssrc(false, mx, my), ssrc(true, mx, my), ratio);
    }
    if kind == 3 {
        let bx = x / 64;
        let by = y / 64;
        let phase = clamp(sh(4) - (bx - by) * 2, 0, 63);
        if phase == 0 { return ssrc(false, x, y); }
        if phase == 63 { return ssrc(true, x, y); }
        let row = 1 + phase * 64 + y % 64;
        let start = sw(0, row);
        let local = x % 64;
        if local < start || local >= start + sw(1, row) { return bg; }
        let k = local - start;
        let sx = (sw(2, row) + sw(4, row) * k) >> 16u;
        let yy = by * 64 + ((sw(3, row) + sw(5, row) * k) >> 16u);
        if yy >= h { return bg; }
        let s = ssrc(phase >= 32, bx * 64 + sx, yy);
        var gloss = TURN_GLOSS;
        var gl = 0u;
        if phase < 13 { gl = gloss[phase]; }
        return select(s, blend_argb(s, 0xffffffu, gl), gl != 0u);
    }
    if kind == 4 {
        let cx = sh(4);
        let cy = sh(5);
        let mw = sh(6);
        let mh = sh(7);
        let mx = select(x - cx, cx - x - 1, x < cx);
        let my = select(y - cy, cy - y - 1, y < cy);
        let v = sdata(mw * mh + sdata(my * mw + mx));
        let dx = (v << 16u) >> 24u;
        let dy = (v << 24u) >> 24u;
        var sx = select(x - dx, x + dx, x < cx);
        var sy = select(y - dy, y + dy, y < cy);
        if sx < 0 { sx = -sx; }
        if sy < 0 { sy = -sy; }
        if sx >= w { sx = w - 1 - (sx - w); }
        if sy >= h { sy = h - 1 - (sy - h); }
        return blend_opaque(ssrc(false, sx, sy), ssrc(true, sx, sy), ratio);
    }
    if kind == 5 {
        let s1 = ssrc(false, x, y);
        let s2 = ssrc(true, x, y);
        if sh(8) == 1 { return s1; }
        if sh(8) == 2 { return s2; }
        let o = vec4<i32>(sh(4), sh(5), sh(6), sh(7));
        let c1 = vec4<i32>(vec4<u32>(s1 >> 16u, s1 >> 8u, s1, s1 >> 24u) & vec4<u32>(255u));
        let c2 = vec4<i32>(vec4<u32>(s2 >> 16u, s2 >> 8u, s2, s2 >> 24u) & vec4<u32>(255u));
        var d: vec4<i32>;
        if c2.w == 0 || c1.w == 0 {
            d = vec4<i32>((c1.x * o.x) & 255, (c1.y * o.y) & 255, (c1.z * o.z) & 255, 0);
            d.w = select((c2.w * o.w) >> 8u, c1.w - ((c1.w * o.w) >> 8u), c2.w == 0);
        } else {
            d = c1 + (((c2 - c1) * o) >> vec4<u32>(8u));
        }
        let b = vec4<u32>(d & vec4<i32>(255));
        return (b.w << 24u) | (b.x << 16u) | (b.y << 8u) | b.z;
    }
    if kind == 6 {
        let sel = sw(x, 1);
        if sel < 0 { return 0u; }
        let hc = h >> 1u;
        let col = select(sw(x, 4), sw(x, 2), sel == 0);
        let slope = select(sw(x, 5), sw(x, 3), sel == 0);
        let srow = ((slope * (y - hc)) >> 8u) + hc;
        if srow < 0 || srow >= h { return 0u; }
        return ssrc(sel != 0, col, srow);
    }
    return 0u;
}
fn scanline(pos: vec2<f32>, a: vec4<f32>) -> vec4<f32> {
    let local = vec2<i32>(floor(pos - params.rect.xy));
    let size = vec2<i32>(round(params.rect.zw));
    if params.a.x <= 0.0 || any(local < vec2<i32>(0)) || any(local >= size) {
        return vec4<f32>(a.rgb / max(a.a, 0.000001), a.a);
    }
    return sout(scanline_pixel(local.x, local.y));
}

@fragment fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    var a=textureLoad(before,vec2<i32>(pos.xy),0);
    if (params.a.z > 6.5) { return scanline(pos.xy, a); }
    if (params.a.z > 5.5) { return scroll(pos.xy); }
    var b=textureLoad(after,vec2<i32>(pos.xy),0);
    if (params.a.z > 4.5) { return zoom_fade(pos.xy, a, b); }
    if (params.a.z > 3.5) { return glitch(pos.xy, a); }
    var w = params.a.x;
    if(params.a.z>1.5 && params.a.z<2.5) {
        // Recover exact bytes from the half-float carrier before integer blend.
        a=floor(a*255.+0.5)/255.;b=floor(b*255.+0.5)/255.;
        w=select(floor(w*255.)/256.,1.,w>=1.);
    } else if (params.a.z > 0.5) { w = rule_weight(pos.xy); }
    let alpha=mix(a.a,b.a,w);
    // Inputs are renderer-composited premultiplied linear pixels. Mix the
    // isolated gamma-space colors and output straight alpha for normal layers.
    var color=mix(gamma(a.rgb/max(a.a,0.000001))*a.a,gamma(b.rgb/max(b.a,0.000001))*b.a,w);
    if(params.a.z>1.5 && params.a.z<2.5) { color=floor(mix(a.rgb,b.rgb,w)*255.+0.0001)/255.; }
    return vec4<f32>(linear(color/max(alpha,0.000001)),alpha);
}
