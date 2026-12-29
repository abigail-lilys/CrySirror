// SPDX-License-Identifier: MPL-2.0
//! Per-opening gain and output precision. No process-global decoder tables.
use crysirror_core::service::{AudioDecodePolicy, ReplayGainMode};
use symphonia::core::{
    codecs::{CODEC_TYPE_OPUS, CODEC_TYPE_VORBIS, CodecType},
    meta::{MetadataRevision, StandardTagKey},
};

#[derive(Default, Clone, Copy)]
pub(super) struct Gains {
    track: Option<f32>,
    album: Option<f32>,
}
fn db(value: &str) -> Option<f32> {
    let s = value.trim();
    let value = s
        .strip_suffix("dB")
        .or_else(|| s.strip_suffix("db"))
        .or_else(|| s.strip_suffix("DB"))
        .unwrap_or(s);
    value.trim().parse::<f32>().ok().filter(|v| v.is_finite())
}
impl Gains {
    pub fn read(&mut self, metadata: &MetadataRevision) {
        for tag in metadata.tags() {
            let slot = if tag.std_key == Some(StandardTagKey::ReplayGainTrackGain)
                || tag.key.eq_ignore_ascii_case("replaygain_track_gain")
            {
                &mut self.track
            } else if tag.std_key == Some(StandardTagKey::ReplayGainAlbumGain)
                || tag.key.eq_ignore_ascii_case("replaygain_album_gain")
            {
                &mut self.album
            } else {
                continue;
            };
            if slot.is_none() {
                *slot = db(&tag.value.to_string())
            }
        }
    }
    pub fn output(self, codec: CodecType, policy: AudioDecodePolicy) -> Output {
        if codec == CODEC_TYPE_VORBIS
            && let Some(v) = policy.vorbis
        {
            let adjustment = match v.replay_gain {
                ReplayGainMode::Off => None,
                ReplayGainMode::Track => self.track,
                ReplayGainMode::Album => self.album.or(self.track),
            }
            .unwrap_or_default();
            let gain = 10.0f32.powf((v.gain_db + adjustment).clamp(-192., 192.) / 20.);
            Output {
                gain,
                pcm16: v.pcm16,
            }
        } else {
            Output {
                gain: 1.,
                pcm16: codec == CODEC_TYPE_OPUS && policy.opus_pcm16,
            }
        }
    }
}
#[derive(Clone, Copy)]
pub(super) struct Output {
    gain: f32,
    pcm16: bool,
}
impl Output {
    pub fn convert(self, x: f32) -> f32 {
        let x = x * self.gain;
        if self.pcm16 {
            (x * 32768.).round().clamp(-32768., 32767.) / 32768.
        } else {
            x.clamp(-16., 16.)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::service::VorbisOutput;
    #[test]
    fn replay_gain_track_album_and_precision() {
        let mut gains = Gains {
            track: db(" -6.0206 dB"),
            album: None,
        };
        let policy = |mode, pcm16| AudioDecodePolicy {
            vorbis: Some(VorbisOutput {
                gain_db: 0.,
                replay_gain: mode,
                pcm16,
            }),
            opus_pcm16: false,
        };
        let album = policy(ReplayGainMode::Album, false);
        assert!((gains.output(CODEC_TYPE_VORBIS, album).convert(1.) - 0.5).abs() < 0.00001);
        gains.album = db("+6.0206db");
        assert!((gains.output(CODEC_TYPE_VORBIS, album).convert(1.) - 2.).abs() < 0.00001);
        assert_eq!(
            gains
                .output(CODEC_TYPE_VORBIS, policy(ReplayGainMode::Track, true))
                .convert(1.),
            0.5
        );
        assert_eq!(
            gains
                .output(CODEC_TYPE_VORBIS, policy(ReplayGainMode::Off, true))
                .convert(2.),
            32767. / 32768.
        );
        assert_eq!(gains.output(CODEC_TYPE_OPUS, album).convert(0.25), 0.25);
        assert!(db("NaN dB").is_none());
    }
}
