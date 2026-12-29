//! Native codec module names bind to the real engine decoder registry. The
//! original modules export ITSSModule/ITSSWaveDecoder, not a TJS class. Their
//! byte decoding, scheduling and mixing are shared CrySirror capabilities.
//! Source references: docs/third-party/krkr-audio-codecs.txt.
use crate::natives::*;
use crysirror_tjs2::{Result, TjsError, runtime::Variant};
pub(crate) fn link(rt: &mut Rt, name: &str) -> Result<()> {
    let codec = match name {
        "kropus.dll" | "wuopus.dll" => "opus",
        "wuvorbis.dll" => "vorbis",
        "wumsadp.dll" => "ms-adpcm",
        "wutcwf.dll" => "tcwf",
        _ => return Err(TjsError::runtime("unknown native audio codec module")),
    };
    if !rt.host().audio_codecs.contains(codec) {
        return Err(unsupported(
            "Plugins.link",
            "required shared audio decoder is unavailable",
        ));
    }
    use crysirror_core::service::{ReplayGainMode, VorbisOutput};
    let args = rt.global_member("__crysirror_arguments").object_handle();
    let arg = |k| {
        args.map(|h| rt.object_member(h, k))
            .unwrap_or(Variant::Void)
    };
    let mut policy = rt.host().audio_decode;
    match codec {
        "vorbis" => {
            let replay_gain = match arg("-vorbis_rg").to_tjs_string()?.as_str() {
                "none" | "no" => ReplayGainMode::Off,
                "album" => ReplayGainMode::Album,
                _ => ReplayGainMode::Track,
            };
            let gain_db = arg("-vorbis_gain").to_real()? as f32;
            if !gain_db.is_finite() {
                return Err(TjsError::runtime("invalid Vorbis gain"));
            }
            policy.vorbis = Some(VorbisOutput {
                gain_db,
                replay_gain,
                pcm16: arg("-vorbis_pcm_format").to_tjs_string()? != "f32",
            });
        }
        "opus" => {
            // ce192414 OpusMainUnit.cpp reads -opus_gain for diagnostics only.
            let _db = arg("-opus_gain").to_real()?;
            policy.opus_pcm16 = arg("-opus_pcm_format").to_tjs_string()? != "f32";
        }
        _ => {}
    }
    rt.host_mut().audio_decode = policy;
    Ok(())
}
