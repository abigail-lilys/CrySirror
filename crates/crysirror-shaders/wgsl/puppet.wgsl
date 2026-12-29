// SPDX-License-Identifier: MPL-2.0
// 2D puppet parts (ADR 0029): textured meshes rendered premultiplied into
// the layer's own target, with stencil masks, then un-premultiplied for the
// layer compositor (which expects straight alpha).
struct In {
    @location(0) position: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(7) screen: vec3<f32>,
    @location(8) alpha_transfer: vec2<f32>,
};
struct Out {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) screen: vec3<f32>,
    @location(3) @interpolate(flat) alpha_transfer: vec2<f32>,
};
struct BackdropOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(6) screen: vec3<f32>,
    @location(7) @interpolate(flat) alpha_transfer: vec2<f32>,
    @location(2) @interpolate(flat) region: vec4<u32>,
    @location(3) @interpolate(flat) cell: u32,
    @location(4) @interpolate(flat) grid: vec4<f32>,
    @location(5) @interpolate(flat) mode: u32,
};
@group(1) @binding(0) var backdrop: texture_2d<f32>;
// A covered part uses slot 1 for coverage. A destination-reading part uses
// slot 1 for the colour snapshot, and slot 2 for the independent coverage.
@group(2) @binding(0) var destination_coverage: texture_2d<f32>;
@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var image_sampler: sampler;

// Stored-channel layers reproduce the legacy sampler and colour blend before
// the final sRGB presentation. Alpha is coverage in either profile.
override stored_channels: bool = false;
override saturate_source: bool = false;
override invert_coverage: bool = false;
fn stored_tap(pixel: vec2<i32>, size: vec2<i32>) -> vec4<f32> {
    let c = textureLoad(image, clamp(pixel, vec2<i32>(0), size - 1), 0);
    let rgb = select(1.055 * pow(c.rgb, vec3<f32>(1.0 / 2.4)) - 0.055,
                     c.rgb * 12.92, c.rgb <= vec3<f32>(0.0031308));
    return vec4<f32>(rgb, c.a);
}
fn part_sample(uv: vec2<f32>) -> vec4<f32> {
    if !stored_channels { return textureSampleLevel(image, image_sampler, uv, 0.0); }
    let size = vec2<i32>(textureDimensions(image, 0));
    let pixel = uv * vec2<f32>(size) - 0.5;
    let base = vec2<i32>(floor(pixel));
    let f = fract(pixel);
    return mix(mix(stored_tap(base, size), stored_tap(base + vec2<i32>(1, 0), size), f.x),
               mix(stored_tap(base + vec2<i32>(0, 1), size), stored_tap(base + vec2<i32>(1), size), f.x), f.y);
}
@vertex fn vs_part(i: In) -> Out {
    var o: Out;
    o.position = vec4<f32>(i.position, 0.0, 1.0);
    o.uv = i.uv;
    o.color = i.color;
    o.screen = i.screen;
    o.alpha_transfer = i.alpha_transfer;
    return o;
}
// The texture colour times the multiply colour, then screened (Cubism 4.02+:
// rgb + s − rgb·s), with the opacity as alpha.
fn screened(c: vec4<f32>, screen: vec3<f32>) -> vec4<f32> {
    return vec4<f32>(c.rgb + screen - c.rgb * screen, c.a);
}
// The 5.3 blend shader screens the premultiplied colour without scaling the
// screen colour by the texel alpha: straight, rgb + s / a − rgb·s.
fn cubism_screened(texel: vec4<f32>, color: vec4<f32>, screen: vec3<f32>) -> vec4<f32> {
    let c = texel * color;
    return vec4<f32>(c.rgb + screen / max(texel.a, 0.00001) - c.rgb * screen, c.a);
}
fn source_color(texel: vec4<f32>, color: vec4<f32>, screen: vec3<f32>) -> vec4<f32> {
    if destination_effect == 5u { return cubism_screened(texel, color, screen); }
    return screened(texel * color, screen);
}
fn transfer_alpha(c: vec4<f32>, ab: vec2<f32>) -> vec4<f32> {
    return vec4<f32>(c.rgb, clamp(c.a * ab.x + ab.y, 0.0, 1.0));
}
fn part_color(i: Out) -> vec4<f32> {
    let c = transfer_alpha(screened(part_sample(i.uv) * i.color, i.screen), i.alpha_transfer);
    // The stored-byte source-over stage saturates MODULATE2X before the
    // source alpha or mask attenuates its contribution to the destination.
    if saturate_source { return clamp(c, vec4<f32>(0.0), vec4<f32>(1.0)); }
    return c;
}
@fragment fn fs_part(i: Out) -> @location(0) vec4<f32> {
    let c = part_color(i);
    return vec4<f32>(c.rgb * c.a, c.a);
}
fn mask_factor(value: f32) -> f32 {
    return select(value, 1.0 - value, invert_coverage);
}
@fragment fn fs_covered(i: Out) -> @location(0) vec4<f32> {
    let c = part_color(i);
    let alpha = c.a * mask_factor(textureLoad(backdrop, vec2<i32>(i.position.xy), 0).r);
    return vec4<f32>(c.rgb * alpha, alpha);
}
@vertex fn vs_backdrop(i: In, @location(3) region: vec4<u32>, @location(4) cell: u32,
                       @location(5) grid: vec4<f32>, @location(6) mode: u32) -> BackdropOut {
    return BackdropOut(vec4<f32>(i.position, 0.0, 1.0), i.uv, i.color, i.screen, i.alpha_transfer, region, cell, grid, mode);
}
// Cubism 5.3 blends (crysirror_puppet::cubism_blend is the reference):
// colour blend `mode & 0xff`, alpha blend `mode >> 8`.
fn cubism_luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.30, 0.59, 0.11));
}
fn cubism_clip(c: vec3<f32>) -> vec3<f32> {
    let l = cubism_luma(c);
    let hi = max(c.r, max(c.g, c.b));
    let lo = min(c.r, min(c.g, c.b));
    var o = c;
    if lo < 0.0 { o = l + (o - l) * l / (l - lo); }
    if hi > 1.0 { o = l + (o - l) * (1.0 - l) / (hi - l); }
    return o;
}
fn cubism_set_luma(c: vec3<f32>, l: f32) -> vec3<f32> {
    return cubism_clip(c + (l - cubism_luma(c)));
}
fn cubism_set_saturation(c: vec3<f32>, s: f32) -> vec3<f32> {
    let hi = max(c.r, max(c.g, c.b));
    let lo = min(c.r, min(c.g, c.b));
    let mid = c.r + c.g + c.b - hi - lo;
    var a = 0.0;
    var m = 0.0;
    if lo < hi { a = s; m = (mid - lo) * s / (hi - lo); }
    if c.r == hi {
        return select(vec3<f32>(a, 0.0, m), vec3<f32>(a, m, 0.0), c.b < c.g);
    } else if c.g == hi {
        return select(vec3<f32>(m, a, 0.0), vec3<f32>(0.0, a, m), c.r < c.b);
    }
    return select(vec3<f32>(0.0, m, a), vec3<f32>(m, 0.0, a), c.g < c.r);
}
fn cubism_burn(s: f32, d: f32) -> f32 {
    if abs(d - 1.0) < 0.000001 { return 1.0; }
    if abs(s) < 0.000001 { return 0.0; }
    return 1.0 - min(1.0, (1.0 - d) / s);
}
fn cubism_dodge(s: f32, d: f32) -> f32 {
    if d <= 0.0 { return 0.0; }
    if s == 1.0 { return 1.0; }
    return min(1.0, d / (1.0 - s));
}
fn cubism_soft(s: f32, d: f32) -> f32 {
    if s <= 0.5 { return d - (1.0 - 2.0 * s) * d * (1.0 - d); }
    if d <= 0.25 { return d + (2.0 * s - 1.0) * d * ((16.0 * d - 12.0) * d + 3.0); }
    return d + (2.0 * s - 1.0) * (sqrt(d) - d);
}
fn cubism_color(mode: u32, s: vec3<f32>, d: vec3<f32>) -> vec3<f32> {
    switch mode {
        case 3u: { return min(s + d, vec3<f32>(1.0)); }
        case 4u: { return s + d; }
        case 5u: { return min(s, d); }
        case 6u: { return s * d; }
        case 7u: { return vec3<f32>(cubism_burn(s.r, d.r), cubism_burn(s.g, d.g), cubism_burn(s.b, d.b)); }
        case 8u: { return max(vec3<f32>(0.0), s + d - 1.0); }
        case 9u: { return max(s, d); }
        case 10u: { return s + d - s * d; }
        case 11u: { return vec3<f32>(cubism_dodge(s.r, d.r), cubism_dodge(s.g, d.g), cubism_dodge(s.b, d.b)); }
        case 12u: { return select(1.0 - 2.0 * (1.0 - s) * (1.0 - d), 2.0 * s * d, d < vec3<f32>(0.5)); }
        case 13u: { return vec3<f32>(cubism_soft(s.r, d.r), cubism_soft(s.g, d.g), cubism_soft(s.b, d.b)); }
        case 14u: { return select(1.0 - 2.0 * (1.0 - s) * (1.0 - d), 2.0 * s * d, s < vec3<f32>(0.5)); }
        case 15u: { return select(min(vec3<f32>(1.0), 2.0 * (s - 0.5) + d), max(vec3<f32>(0.0), 2.0 * s + d - 1.0), s < vec3<f32>(0.5)); }
        case 16u: {
            let range = max(d.r, max(d.g, d.b)) - min(d.r, min(d.g, d.b));
            return cubism_set_luma(cubism_set_saturation(s, range), cubism_luma(d));
        }
        case 17u: { return cubism_set_luma(s, cubism_luma(d)); }
        default: { return s; }
    }
}
fn cubism_weights(mode: u32, sa: f32, da: f32) -> vec3<f32> {
    switch mode {
        case 1u: { return vec3<f32>(sa * da, 0.0, da * (1.0 - sa)); }
        case 2u: { return vec3<f32>(0.0, 0.0, da * (1.0 - sa)); }
        case 3u: { return vec3<f32>(min(sa, da), max(sa - da, 0.0), max(da - sa, 0.0)); }
        case 4u: { return vec3<f32>(max(sa + da - 1.0, 0.0), min(sa, 1.0 - da), min(da, 1.0 - sa)); }
        default: { return vec3<f32>(sa * da, sa * (1.0 - da), da * (1.0 - sa)); }
    }
}
fn cubism_composite(mode: u32, src: vec4<f32>, dst: vec4<f32>, coverage: f32) -> vec4<f32> {
    let sa = src.a * coverage;
    let s = select(src.rgb, vec3<f32>(0.0), src.a < 0.00001);
    let d = select(dst.rgb / max(dst.a, 0.00001), vec3<f32>(0.0), dst.a < 0.00001);
    let p = cubism_weights(mode >> 8u, sa, dst.a);
    let rgb = cubism_color(mode & 0xffu, s, d) * p.x + s * p.y + d * p.z;
    return vec4<f32>(rgb, p.x + p.y + p.z);
}
override destination_effect: u32 = 0u;
fn stored_grid_tap(index: vec2<u32>, grid: vec4<f32>, extent: vec2<u32>) -> vec2<u32> {
    let uv = fma(vec2<f32>(index), grid.xy, grid.zw);
    let fixed_uv = vec2<u32>(fract(uv) * 2097152.0);
    // Split the product so even a 4096-pixel target fits u32.
    return (((fixed_uv >> vec2<u32>(10u)) * extent) +
            (((fixed_uv & vec2<u32>(1023u)) * extent) >> vec2<u32>(10u))) >> vec2<u32>(11u);
}
fn composite_destination(i: BackdropOut, src: vec4<f32>, dst: vec4<f32>, coverage: f32) -> vec4<f32> {
    if destination_effect == 5u {
        return cubism_composite(i.mode, src, dst, coverage);
    }
    var base = dst.rgb;
    var effected = min(src.rgb * dst.a, dst.rgb);
    if destination_effect == 1u {
        // A stored-channel dodge reads a UNORM8 destination texture. A
        // sub-byte residue from an HDR accumulator must not become white.
        if stored_channels {
            base = round(clamp(base, vec3<f32>(0.0), vec3<f32>(1.0)) * 255.0) / 255.0;
        }
        effected = min(vec3<f32>(1.0), base / max(vec3<f32>(1e-21), 1.0 - src.rgb));
    } else if destination_effect == 2u || destination_effect == 3u {
        let selector = select(dst.rgb, src.rgb, destination_effect == 3u);
        effected = select(2.0 * src.rgb * dst.rgb,
                          1.0 - 2.0 * (1.0 - src.rgb) * (1.0 - dst.rgb),
                          selector >= vec3<f32>(0.5));
    } else if destination_effect == 4u {
        let local = vec2<u32>(i.position.xy) - i.region.xy;
        let tap = local / i.cell * i.cell + i.cell / 2u;
        // Native destination UVs repeat inside the clipped copy. The pooled
        // backdrop allocation may extend beyond it.
        var center = min(tap, i.region.zw - 1u);
        if stored_channels && i.cell > 1u {
            center = stored_grid_tap(local / i.cell, i.grid, i.region.zw);
        }
        effected = textureLoad(backdrop, vec2<i32>(center), 0).rgb;
    }
    return vec4<f32>(mix(base, effected, src.a * coverage), dst.a);
}
fn backdrop_color(i: BackdropOut) -> vec4<f32> {
    let pixel = vec2<u32>(i.position.xy);
    if any(pixel < i.region.xy) || any(pixel >= i.region.xy + i.region.zw) {
        discard;
    }
    return textureLoad(backdrop, vec2<i32>(pixel - i.region.xy), 0);
}
@fragment fn fs_destination(i: BackdropOut) -> @location(0) vec4<f32> {
    let src = transfer_alpha(source_color(part_sample(i.uv), i.color, i.screen), i.alpha_transfer);
    let dst = backdrop_color(i);
    return composite_destination(i, src, dst, 1.0);
}
@fragment fn fs_destination_covered(i: BackdropOut) -> @location(0) vec4<f32> {
    let src = transfer_alpha(source_color(part_sample(i.uv), i.color, i.screen), i.alpha_transfer);
    let dst = backdrop_color(i);
    let coverage = mask_factor(textureLoad(destination_coverage, vec2<i32>(i.position.xy), 0).r);
    return composite_destination(i, src, dst, coverage);
}
@fragment fn fs_coverage(i: Out) -> @location(0) vec4<f32> {
    let alpha = transfer_alpha(textureSample(image, image_sampler, i.uv) * i.color, i.alpha_transfer).a;
    return vec4<f32>(alpha);
}
// Mask coverage: stencil only, where the mask part is substantially opaque.
@fragment fn fs_mask(i: Out) -> @location(0) vec4<f32> {
    let a = transfer_alpha(textureSample(image, image_sampler, i.uv) * i.color, i.alpha_transfer).a;
    if a < 0.5 {
        discard;
    }
    return vec4<f32>(0.0);
}

@vertex fn vs_full(@builtin(vertex_index) v: u32) -> Out {
    let p = vec2<f32>(f32((v << 1u) & 2u), f32(v & 2u));
    var o: Out;
    o.position = vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
    o.uv = vec2<f32>(p.x, 1.0 - p.y);
    o.color = vec4<f32>(1.0);
    o.screen = vec3<f32>(0.0);
    o.alpha_transfer = vec2<f32>(1.0, 0.0);
    return o;
}
@fragment fn fs_unpremultiply(i: Out) -> @location(0) vec4<f32> {
    let c = textureLoad(image, vec2<i32>(i.position.xy), 0);
    if c.a <= 1e-5 {
        return vec4<f32>(0.0);
    }
    let rgb = c.rgb / c.a;
    if stored_channels {
        let v = clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0));
        return vec4<f32>(select(pow((v + 0.055) / 1.055, vec3<f32>(2.4)), v / 12.92, v <= vec3<f32>(0.04045)), c.a);
    }
    return vec4<f32>(rgb, c.a);
}
