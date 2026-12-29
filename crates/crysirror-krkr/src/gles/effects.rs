// SPDX-License-Identifier: MPL-2.0
//! wamsoft/krkrgles 84b98bf21d8be6899c8a8abc4f4acd17f5688463
//! GLES.cpp, GLClip.cpp and GLEffect.cpp command arguments.
use super::*;
use crysirror_image::texture_batch::{
    Mask,
    gl_effect::{self as gl, Stage},
};

fn table(stages: &mut Vec<Stage>, fused: bool) -> &mut [[u8; 256]; 3] {
    if !fused {
        stages.push(Stage::Lookup(Box::new([std::array::from_fn(|i| i as u8); 3])));
    }
    match stages.last_mut() {
        Some(Stage::Lookup(t)) => t,
        _ => unreachable!(),
    }
}
fn compose(t: &mut [[u8; 256]; 3], next: [&[u8; 256]; 3]) {
    for (c, n) in t.iter_mut().zip(next) {
        for v in c.iter_mut() {
            *v = n[*v as usize];
        }
    }
}

/// GLEffectChain::compile: consecutive table commands share one lookup,
/// consecutive pointwise commands share passes of at most 32 operations.
/// Unknown commands and non-dictionary entries are skipped like the
/// plug-in, which only logs them.
pub(crate) fn commands(rt: &Rt, a: &[V]) -> Result<Vec<Stage>> {
    let Some(list) = a
        .first()
        .and_then(V::object_handle)
        .and_then(|h| rt.array_elements(h))
    else {
        return Ok(vec![]);
    };
    if list.len() > 4096 {
        return Err(err("effect command limit"));
    }
    let mut out = Vec::new();
    #[derive(PartialEq)]
    enum Run {
        None,
        Lookup,
        Point,
    }
    let mut run = Run::None;
    for entry in list.iter() {
        let Some(h) = entry.object_handle() else {
            continue;
        };
        let has = |key: &str| !matches!(rt.object_member(h, key), V::Void);
        let int = |key: &str, default: i64| -> Result<i32> {
            match rt.object_member(h, key) {
                V::Void => Ok(default as i32),
                n => Ok(n.to_integer()? as i32),
            }
        };
        let real = |key: &str, default: f64| -> Result<f64> {
            match rt.object_member(h, key) {
                V::Void => Ok(default),
                n => n.to_real(),
            }
        };
        let cmd = rt.object_member(h, "cmd").to_tjs_string()?;
        let point = |out: &mut Vec<Stage>, run: &mut Run, op: i32, p: [f32; 4]| {
            let full = matches!(out.last(), Some(Stage::Pointwise(v)) if v.len() >= gl::MAX_OPS);
            if *run != Run::Point || full {
                out.push(Stage::Pointwise(Vec::new()));
            }
            *run = Run::Point;
            if let Some(Stage::Pointwise(v)) = out.last_mut() {
                v.push((op, p));
            }
        };
        match cmd.as_str() {
            "gamma" | "adjustGamma" => {
                let channels = if has("value") {
                    let t = gl::gamma_table(real("value", 1.)?, 0, 255);
                    [t; 3]
                } else {
                    let mut t = [[0; 256]; 3];
                    for (i, c) in ["r", "g", "b"].iter().enumerate() {
                        t[i] = gl::gamma_table(
                            real(&format!("{c}gamma"), 1.)?,
                            int(&format!("{c}floor"), 0)?,
                            int(&format!("{c}ceil"), 255)?,
                        );
                    }
                    t
                };
                let t = table(&mut out, run == Run::Lookup);
                compose(t, [&channels[0], &channels[1], &channels[2]]);
                run = Run::Lookup;
            }
            "light" => {
                let l = gl::light_table(int("brightness", 0)?, int("contrast", 0)?);
                let t = table(&mut out, run == Run::Lookup);
                compose(t, [&l; 3]);
                run = Run::Lookup;
            }
            "lut" => {
                let t = table(&mut out, run == Run::Lookup);
                run = Run::Lookup;
                let Some(entries) = rt
                    .object_member(h, "table")
                    .object_handle()
                    .and_then(|t| rt.array_elements(t))
                else {
                    continue;
                };
                let mut l = [0u8; 256];
                for (k, v) in l.iter_mut().enumerate() {
                    *v = match entries.get(k) {
                        Some(n) => n.to_integer()?.clamp(0, 255) as u8,
                        None => k as u8,
                    };
                }
                compose(t, [&l; 3]);
            }
            "grayscale" => point(&mut out, &mut run, gl::GRAYSCALE, [0.; 4]),
            "colorize" => {
                let hue = int("hue", 0)? as f32 / 255.;
                let sat = int("sat", int("saturation", 0)?.into())? as f32 / 255.;
                let blend = (real("blend", 1.)? as f32).clamp(0., 1.);
                point(&mut out, &mut run, gl::COLORIZE, [hue, sat, blend, 0.]);
            }
            "modulate" => {
                let hue = (f64::from(int("hue", 0)?) / 360.) as f32;
                let sat = (f64::from(int("sat", int("saturation", 0)?.into())?) / 100.) as f32;
                let lum = (f64::from(int("lum", int("luminance", 0)?.into())?) / 100.) as f32;
                point(&mut out, &mut run, gl::MODULATE, [hue, sat, lum, 0.]);
            }
            "noise" => point(
                &mut out,
                &mut run,
                gl::NOISE,
                [int("level", 0)? as f32, 0., 0., 0.],
            ),
            "generateWhiteNoise" | "whiteNoise" => {
                point(&mut out, &mut run, gl::WHITE_NOISE, [0.; 4])
            }
            "overcolor" => {
                let color = int("color", 0)? as u32;
                let [a, r, g, b] = color.to_be_bytes().map(|v| f32::from(v) / 255.);
                let a = a * (int("opacity", 255)? as f32 / 255.);
                let op = gl::OVERCOLOR_BASE.wrapping_add(int("type", 2)?);
                point(&mut out, &mut run, op, [r, g, b, a]);
            }
            "boxBlur" => {
                run = Run::None;
                let radius = int("area", int("radius", 1)?.into())?;
                out.push(Stage::Blur {
                    weights: gl::box_weights(radius),
                    iterations: int("iter", 1)?.max(1) as usize,
                });
            }
            "gaussianBlur" => {
                run = Run::None;
                let weights = gl::gaussian_weights(real("radius", 1.)? as f32).map_err(err)?;
                out.push(Stage::Blur {
                    weights,
                    iterations: 1,
                });
            }
            _ => {}
        }
    }
    Ok(out)
}

fn mask(rt: &mut Rt, a: &[V]) -> Result<Mask> {
    let src = object(a)?;
    let (size, source) = match rt.host().gles.textures.get(&src.0) {
        Some(t) => t.clone(),
        None => crate::province_ex::pixels(rt, src, "GLESAdaptor mask")?,
    };
    Ok(Mask {
        size,
        source,
        origin: [arg(a, 1)?.to_real()? as f32, arg(a, 2)?.to_real()? as f32],
    })
}

pub(super) fn install(rt: &mut Rt, h: H) {
    for name in [
        "beginEffect",
        "endEffect",
        "beginMaskClip",
        "endMaskClip",
        "beginStencilClip",
        "endStencilClip",
    ] {
        rt.register_object_native(h, name, move |rt: &mut Rt, t, a: Vec<V>| {
            let h = this_of(rt, t, name)?;
            let is_mask = name.ends_with("MaskClip");
            record(rt, h)?;
            // Resolve layer inputs before borrowing the capture.
            let input = match name {
                "beginStencilClip" => Some(mask(rt, &a)?),
                "endMaskClip" => match a.first() {
                    Some(v) if object_arg(v).is_some() => Some(mask(rt, &a)?),
                    _ => None,
                },
                _ => None,
            };
            let c = record(rt, h)?;
            if c.draws.len() + c.meshes.len() >= 1024 {
                return Err(err("capture command budget"));
            }
            let mut bytes = 0;
            let cmd = match name {
                "beginMaskClip" | "beginEffect" => {
                    if c.stack.len() >= 16 {
                        return Err(err("group nesting limit"));
                    }
                    c.stack.push(is_mask);
                    Command::Begin
                }
                "beginStencilClip" => {
                    let mask = input.ok_or_else(|| err("missing mask"))?;
                    bytes = mask.source.len();
                    Command::Stencil(Some((mask, arg(&a, 3)?.to_integer()?.clamp(1, 255) as u8)))
                }
                "endStencilClip" => Command::Stencil(None),
                _ => {
                    if name == "endEffect" && a.is_empty() {
                        return Err(TjsError::bad_param_count());
                    }
                    // Both end calls pop the shared capture stack and ignore
                    // it when empty.
                    if c.stack.is_empty() {
                        return Ok(V::Void);
                    }
                    let clip = c.clip;
                    let blend = blend(value(rt, h, "__blendMode")?)?;
                    let (mask, effects, opacity, seed) = if is_mask {
                        let m = input;
                        bytes = m.as_ref().map_or(0, |m| m.source.len());
                        (m, vec![], 255, 0.)
                    } else {
                        let opacity = a
                            .get(1)
                            .filter(|v| !matches!(v, V::Void))
                            .map(V::to_integer)
                            .transpose()?
                            .unwrap_or(255)
                            .clamp(0, 255) as u8;
                        let effects = commands(rt, &a)?;
                        // mEffectSeed advances once per endEffect for the
                        // adaptor's lifetime.
                        let seed = match rt.object_member(h, "__effectSeed") {
                            V::Real(v) => v as f32,
                            _ => 0.,
                        } + 1.;
                        rt.set_object_member(h, "__effectSeed", V::Real(f64::from(seed)));
                        (None, effects, opacity, seed)
                    };
                    Command::Composite {
                        mask,
                        effects,
                        seed,
                        opacity,
                        blend,
                        clip,
                    }
                }
            };
            let c = record(rt, h)?;
            if bytes + c.bytes > 128 << 20 {
                return Err(err("capture mask budget"));
            }
            c.bytes += bytes;
            if matches!(cmd, Command::Composite { .. }) {
                c.stack.pop();
            }
            c.draws.push(cmd);
            Ok(V::Void)
        });
    }
}
