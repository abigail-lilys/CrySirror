// SPDX-License-Identifier: MPL-2.0
//! FlashPlayer controls (krkr2 dec49af9 flashPlayer/main.cpp and manual.tjs).
use super::*;
use V::{Integer as I, String as S};
use crysirror_flash::{MovieCommand as C, MovieSettings, MovieValue as M};

#[derive(Default)]
pub(super) struct State {
    pub settings: MovieSettings,
    pub wait: Option<Return>,
    pub levels: std::collections::BTreeSet<i32>,
    pub awaiting_composite: bool,
    pub stage: [u32; 2],
    pub view: Option<[f64; 4]>,
    pub error: String,
}
#[derive(Clone, Copy)]
pub(super) enum Return {
    Value,
    Number,
    Frame,
    Handled,
    Level(i32, bool),
}

fn encode(rt: &Rt, v: &V, depth: usize, budget: &mut usize) -> Result<M> {
    if depth > 16 || *budget == 0 {
        return Err(err("Flash argument depth or count"));
    }
    *budget -= 1;
    Ok(match v {
        V::Null => M::Null,
        V::Void => M::Undefined,
        V::Integer(n) => M::Number(*n as f64),
        V::Real(n) => M::Number(*n),
        S(s) if s.len() <= 1 << 20 => M::String(s.clone()),
        V::Object(h) => {
            if let Some(a) = rt.array_elements(*h) {
                M::List(
                    a.iter()
                        .map(|x| encode(rt, x, depth + 1, budget))
                        .collect::<Result<_>>()?,
                )
            } else {
                M::Object(
                    rt.object_members(*h)
                        .into_iter()
                        .map(|(k, v)| Ok((k, encode(rt, &v, depth + 1, budget)?)))
                        .collect::<Result<_>>()?,
                )
            }
        }
        _ => return Err(err("unsupported Flash argument")),
    })
}
fn value(rt: &mut Rt, m: M, depth: usize, budget: &mut usize) -> Result<V> {
    if depth > 16 || *budget == 0 {
        return Err(err("Flash result depth or count"));
    }
    *budget -= 1;
    Ok(match m {
        M::Undefined => V::Void,
        M::Null => V::Null,
        M::String(s) => S(s),
        M::Bool(b) => I(b.into()),
        M::Number(n) => V::Real(n),
        M::Object(o) => {
            let h = rt.alloc_dictionary_object();
            for (k, m) in o {
                let v = value(rt, m, depth + 1, budget)?;
                rt.set_object_member(h, k, v);
            }
            V::Object(h)
        }
        M::List(a) => {
            let a = a
                .into_iter()
                .map(|m| value(rt, m, depth + 1, budget))
                .collect::<Result<_>>()?;
            V::Object(rt.alloc_array_object(a))
        }
    })
}
pub(super) fn decode(rt: &mut Rt, kind: Return, m: M) -> Result<V> {
    let v = value(rt, m, 0, &mut 4096)?;
    Ok(match kind {
        Return::Value => v,
        Return::Number => V::Real(v.to_real()?),
        Return::Frame => I(v.to_integer()?.saturating_sub(1)),
        Return::Handled => I(1),
        Return::Level(..) => V::Void,
    })
}

fn send(rt: &mut Rt, t: Option<H>, cmd: C, kind: Return) -> Result<V> {
    if !rt.host().can_suspend {
        return Err(err("movie command requires resumable script"));
    }
    let p = player(rt, t)?;
    let s = p.session.as_mut().ok_or_else(|| err("no loaded SWF"))?;
    s.command(cmd).map_err(err)?;
    p.controls.error.clear();
    p.controls.wait = Some(kind);
    rt.request_suspend();
    Ok(V::Void)
}

fn update_view(p: &mut Player, op: &str, a: &[V]) -> Result<()> {
    let arg = |i: usize| a.get(i).ok_or_else(TjsError::bad_param_count)?.to_real();
    let w = f64::from(p.controls.stage[0].max(1));
    let h = f64::from(p.controls.stage[1].max(1));
    let [x, y, s, t] = p.controls.view.unwrap_or([0., 0., 1., 1.]);
    let view = match op {
        "setZoomRect" => {
            // The ActiveX rectangle is in twips.
            let (x0, y0, x1, y1) = (arg(0)?, arg(1)?, arg(2)?, arg(3)?);
            [
                x0 / (20. * w),
                y0 / (20. * h),
                (x1 - x0) / (20. * w),
                (y1 - y0) / (20. * h),
            ]
        }
        "zoom" => {
            let factor = arg(0)? / 100.;
            if factor == 0. {
                [0., 0., 1., 1.]
            } else {
                [
                    x + s * (1. - factor) / 2.,
                    y + t * (1. - factor) / 2.,
                    s * factor,
                    t * factor,
                ]
            }
        }
        _ => {
            let (dx, dy) = match arg(2)? as i32 {
                0 => (arg(0)? / w, arg(1)? / h),
                1 => (arg(0)? * s / 100., arg(1)? * t / 100.),
                _ => return Err(err("pan mode")),
            };
            [x + dx, y + dy, s, t]
        }
    };
    if view.iter().any(|x| !x.is_finite()) || view[2] <= 0. || view[3] <= 0. {
        return Err(err("invalid Flash view"));
    }
    p.controls.view = Some(view);
    p.refresh = true;
    Ok(())
}

fn dispatch(rt: &mut Rt, t: Option<H>, name: &str, a: &[V]) -> Result<V> {
    let arg = |i: usize| a.get(i).ok_or_else(TjsError::bad_param_count);
    let text = |i| arg(i)?.to_tjs_string();
    let int = |i| arg(i)?.to_integer();
    let mut kind = Return::Value;
    let cmd = match name {
        "loadMovie" => {
            let level = i32::try_from(int(0)?).map_err(err)?;
            let source = text(1)?;
            if level < 0 {
                return Err(TjsError::invalid_param());
            }
            if level == 0 {
                if !open(rt, t, source)?.is_truthy() {
                    return Err(err("missing SWF storage"));
                }
                return Ok(V::Void);
            }
            let path = if source.is_empty() {
                None
            } else {
                let name = rt.host().storage()?.resolve(&source)
                    .filter(|s| s.to_ascii_lowercase().ends_with(".swf"))
                    .ok_or_else(|| err("missing SWF storage"))?;
                Some(VfsPath::new(Mount::Asset, &name).map_err(err)?)
            };
            kind = Return::Level(level, path.is_some());
            C::LoadLevel { level, path }
        }
        "getLastTJSError" => return Ok(S(player(rt, t)?.controls.error.clone())),
        "callFunction" => {
            let name = text(0)?;
            let mut budget = 4096;
            C::Call(
                name,
                a[1..]
                    .iter()
                    .map(|v| encode(rt, v, 0, &mut budget))
                    .collect::<Result<_>>()?,
            )
        }
        "doMouseWheel" => {
            let _shift = int(0)?;
            kind = Return::Handled;
            C::Wheel {
                x: int(2)? as i32,
                y: int(3)? as i32,
                lines: int(1)? as f64 / 120.,
            }
        }
        "doMouseLeave" | "doMouseEnter" => C::MouseInside(name == "doMouseEnter"),
        "zoom" | "setZoomRect" | "pan" => {
            update_view(player(rt, t)?, name, a)?;
            return Ok(V::Void);
        }
        "getVariable" => C::GetVariable(text(0)?),
        "setVariable" => C::SetVariable(text(0)?, text(1)?),
        "tGetProperty" | "tGetPropertyNum" | "tSetProperty" | "tSetPropertyNum" => {
            let set = match name {
                "tSetProperty" => Some(M::String(text(2)?)),
                "tSetPropertyNum" => Some(M::Number(arg(2)?.to_real()?)),
                "tGetPropertyNum" => {
                    kind = Return::Number;
                    None
                }
                _ => None,
            };
            C::Property {
                target: text(0)?,
                index: u8::try_from(int(1)?).map_err(err)?,
                set,
            }
        }
        "tCurrentLabel" => match text(0)?.as_str() {
            "" | "/" | "_root" | "_level0" => C::CurrentLabel,
            path => C::TargetLabel(path.to_owned()),
        },
        "tCurrentFrame" => {
            let target = text(0)?;
            if matches!(target.as_str(), "" | "/" | "_root" | "_level0") {
                return Ok(I(frame(player(rt, t)?)));
            }
            kind = Return::Frame;
            C::Property {
                target,
                index: 4,
                set: None,
            }
        }
        "tGotoLabel" | "tCallLabel" => C::Label {
            target: text(0)?,
            label: text(1)?,
            call: name == "tCallLabel",
        },
        "tGotoFrame" | "tCallFrame" => C::Frame {
            target: text(0)?,
            frame: u16::try_from(int(1)?).map_err(err)?,
            call: name == "tCallFrame",
        },
        "tPlay" | "tStopPlay" => C::Playing {
            target: text(0)?,
            play: name == "tPlay",
        },
        "enforceLocalSecurity" => {
            // The only available navigator is already permanently confined.
            return Ok(V::Void);
        }
        "disableLocalSecurity" => {
            return Err(err("the client storage boundary cannot be disabled"));
        }
        _ => return Err(TjsError::not_implemented()),
    };
    send(rt, t, cmd, kind)
}

const SCALE: [&str; 4] = ["showall", "noborder", "exactfit", "noscale"];
const QUALITY: [&str; 4] = ["low", "high", "medium", "best"];
const ALIGN: [(u8, char); 4] = [(1, 'L'), (2, 'R'), (4, 'T'), (8, 'B')];
fn get(p: &Player, k: &str) -> Result<V> {
    let s = &p.controls.settings;
    Ok(match k {
        "alighMode" => I(s.align.into()),
        "sAlign" => S(ALIGN
            .iter()
            .filter_map(|&(mask, c)| (s.align & mask != 0).then_some(c))
            .collect()),
        "quality" => I(QUALITY.iter().position(|&n| n == s.quality).unwrap_or(1) as i64),
        "quality2" => S(s.quality.to_ascii_uppercase()),
        "scaleMode" => I(s.scale.into()),
        "scale" => S(SCALE[s.scale as usize].to_owned()),
        "flashVars" => S(s.flash_vars.clone()),
        "backgroundColor" => I(s.background.map(i64::from).unwrap_or(-1)),
        "bgColor" => S(s.background.map(|v| format!("{v:06X}")).unwrap_or_default()),
        "menu" => I(s.menu.into()),
        "flashVersion" => I(i64::from(InlineSwf::PLAYER_VERSION) << 16),
        "allowScriptAccess" => S("never".into()),
        "base" | "swRemote" | "profileAddress" | "movieData" => S(String::new()),
        "profilePort" | "deviceFont" | "profile" | "seamlessTabbing" | "embedMovie" => I(0),
        _ => return Err(TjsError::not_implemented()),
    })
}
fn set(rt: &mut Rt, t: Option<H>, k: &str, v: V) -> Result<()> {
    let p = player(rt, t)?;
    let mut s = p.controls.settings.clone();
    match k {
        "flashVars" => {
            let vars = v.to_tjs_string()?;
            if vars.len() > 1 << 20 {
                return Err(err("FlashVars limit"));
            }
            s.flash_vars = vars;
        }
        "alighMode" => s.align = v.to_integer()? as u8 & 15,
        "sAlign" => {
            s.align = 0;
            for c in v.to_tjs_string()?.to_uppercase().chars() {
                s.align |= ALIGN
                    .iter()
                    .find(|(_, ch)| *ch == c)
                    .ok_or_else(TjsError::invalid_param)?
                    .0;
            }
        }
        "menu" => s.menu = v.is_truthy(),
        "backgroundColor" => s.background = Some(v.to_integer()? as u32 & 0xffffff),
        "bgColor" => {
            s.background = Some(
                u32::from_str_radix(v.to_tjs_string()?.trim_start_matches('#'), 16).map_err(err)?
                    & 0xffffff,
            )
        }
        "quality" => {
            s.quality = QUALITY
                .get(v.to_integer()? as usize)
                .ok_or_else(TjsError::invalid_param)?
                .to_string()
        }
        "quality2" => {
            let q = v.to_tjs_string()?.to_ascii_lowercase();
            if !QUALITY.contains(&q.as_str()) {
                return Err(TjsError::invalid_param());
            }
            s.quality = q;
        }
        "scaleMode" => {
            let n = v.to_integer()?;
            if !(0..4).contains(&n) {
                return Err(TjsError::invalid_param());
            }
            s.scale = n as u8;
        }
        "scale" => {
            s.scale = SCALE
                .iter()
                .position(|&s| s.eq_ignore_ascii_case(&v.to_tjs_string().unwrap_or_default()))
                .ok_or_else(TjsError::invalid_param)? as u8
        }
        "flashVersion" => return Err(TjsError::access_denied()),
        _ => {
            if v == get(p, k)? {
                return Ok(());
            }
            return Err(err(format!("FlashPlayer.{k} requires an ActiveX host")));
        }
    }
    if let Some(session) = &mut p.session
        && k != "flashVars"
    {
        session.configure(s.clone());
        p.refresh = true;
    }
    p.controls.settings = s;
    Ok(())
}
pub(super) fn install(rt: &mut Rt, h: H) {
    for name in [
        "loadMovie",
        "doMouseEnter",
        "doMouseLeave",
        "doMouseWheel",
        "zoom",
        "pan",
        "setZoomRect",
        "getVariable",
        "setVariable",
        "callFunction",
        "getLastTJSError",
        "tCurrentFrame",
        "tCurrentLabel",
        "tGotoFrame",
        "tGotoLabel",
        "tCallFrame",
        "tCallLabel",
        "tPlay",
        "tStopPlay",
        "tSetProperty",
        "tGetProperty",
        "tSetPropertyNum",
        "tGetPropertyNum",
        "enforceLocalSecurity",
        "disableLocalSecurity",
    ] {
        rt.register_object_native(h, name, move |rt: &mut Rt, t, a: Vec<V>| {
            dispatch(rt, t, name, &a)
        });
    }
    for key in [
        "alighMode",
        "sAlign",
        "quality",
        "quality2",
        "scaleMode",
        "scale",
        "flashVars",
        "backgroundColor",
        "bgColor",
        "menu",
        "flashVersion",
        "allowScriptAccess",
        "deviceFont",
        "embedMovie",
        "seamlessTabbing",
        "profile",
        "profileAddress",
        "profilePort",
        "base",
        "swRemote",
        "movieData",
    ] {
        rt.register_object_native_property(
            h,
            key,
            move |rt, t| get(player(rt, t)?, key),
            move |rt, t, v| set(rt, t, key, v),
        );
    }
}
