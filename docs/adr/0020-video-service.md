# 0020: Engine video service over the Siglus decoders

Status: accepted.

## Context

Video codecs are shared engine capabilities. The original Siglus codec sources
were `siglus_omv_decoder`/`theora-rs` (OMV and Ogg/Theora), `na_mpeg2_decoder`
(MPEG-1/2 PS/ES with MPA/AC-3) and `na_wmv_player` (ASF with WMV2/WMV3/VC-1/WMA).
The adopted first-class codec crates retain provenance and applicable notices in
their SOURCE.json records; the former siglus-upstream package is retired.

## Decision

`crysirror-video` (safe, device-free) sniffs the container (`OggS`, the ASF
GUID, MPEG pack/sequence start codes, or an OMV header whose size points
at an Ogg page) and returns RGBA8 frames with presentation times through one
`VideoStream` trait. Unknown or undecodable data fails.

- OMV/Theora uses the VM's own header parser and RGB/RGBA/YUV conversion via
  the new `siglus_scene_vm::movie::omv_public` wrappers (UPSTREAM change 5), so
  alpha rows and display sizes match Siglus exactly.
- MPEG mirrors `siglus_scene_vm`: the whole stream is pushed, then flushed,
  and frames are timed by index at the sequence header's frame rate.
- ASF uses `AsfWmv2Decoder` timestamps and `yuv420p_to_rgba_scaled`.

`Player` presents the frame due at a time, loops by rewinding and reports the
end. Playback state is engine data: each client `ClientWorld` holds named
`VideoSpec {asset, looping, playing, time_ms, slot}` changed by
`WorldCommand::SetVideo`, and `time_ms` advances with the 16 ms world step while
playing and the client is not paused. Saves therefore restore the same
picture. The runtime keeps a decoder per (client, name), rebuilds it when the
asset/loop changes or time goes backwards, and publishes new frames to the
client's dynamic surface slot (`__surface/1000+`, at most 8 videos per
client). Any layer image or texture path naming that surface shows the video.
Scripts: `World.playVideo(name, asset, {loop?, paused?}) → surface path`,
`pauseVideo`, `resumeVideo`, `seekVideo`, `stopVideo`, `video(name)`. The Python
schema accepts `set_video`.
