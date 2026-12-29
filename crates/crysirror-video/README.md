# Shared CPU video

`open` dispatches OMV/Theora, MPEG, AVI, WMV and MP4 from bytes. `isobmff::Mp4Stream`
also accepts an owned, seekable reader so the runtime can read through an asset
capability without copying an entire movie. It decodes AVC/H.264, HEVC/H.265 and
AV1 into engine-owned RGBA8 frames with presentation timestamps. It opens no
window, GPU, audio device, filesystem path or decoder process.

The Media service owns workers, bounded four-frame queues, cancellation, error
publication and playback clocks. `Mp4Stream::seek` resets codec reference state,
seeks to a sync sample, and discards pre-roll before publishing the target frame.
The decoder itself runs serial within its already-budgeted engine worker.

Sources and exact versions/commits are in `SOURCE.json`. OxideAV is an MIT Rust
library dependency; it is not a legacy game engine. The three codec Git commits
are pinned because their same-numbered published releases lacked decoded output
shape/pixel-format reporting. Rust 1.95 or newer is required. The existing AC-3
implementation stays at oxideav-ac3 0.0.10, sharing core 0.1.42.

Limits are explicit: 1 GiB encoded input, 64 MiB container metadata, 64 MiB
compressed packets and RGBA frames. Sequence headers are checked before decode
because these upstream codec revisions do not enforce their `DecoderLimits`
parameter. Coded dimensions are bounded to 8192 per axis and 8,388,608 pixels.
These are per-stream limits, not a bound on the entire decoder's reference-picture
memory. Layered codecs, encrypted tracks, and sample-description switching fail
explicitly. HDR tone mapping and hardware decode are not implemented. The RGBA8
conversion uses nearest chroma expansion; 10-bit input is quantized to 8-bit.

MP4 audio is not yet implemented. With Media audio enabled, a movie containing an
audio track reports an explicit error. The caller may deliberately set
`audio: false` to play its video. Audio-free MP4 works with default Media options.

The default release tests use self-generated 64×64, five-frame clips: H.264
Baseline/Main with B frames, HEVC Main/Main10, and AV1 Main 8/10-bit. They assert
frame count, dimensions, PTS, independent FFmpeg reference RGB samples,
seek/rewind identity, cancellation, EOF and malformed input. These samples do not
establish exhaustive codec/profile conformance or realtime 4K performance.
`tests/fixtures/generate_mp4.py` reproduces test data and reference samples;
FFmpeg is only the offline fixture encoder/reference decoder. Tests themselves
need no FFmpeg, external assets or device.

## RIFF/AVI

`open` and `avi::stream::Movie<R>` share a single RIFF reader for byte buffers
and seekable sources. The runtime probes the first video track and uses a
separate cursor for audio. Stream scale, rate and start determine timestamps.
Empty frame chunks advance time. Palette changes apply to later pictures
without advancing the clock. Rewind resets reference pictures and palettes.

| Video format | Packet handling |
| --- | --- |
| DIB | 1, 4 and 8-bit indexed pixels, RGB555, BGR24, BGRX32 and 16/32-bit bitfields. Rows are DWORD aligned. The unused high byte of BI_RGB is opaque on output. |
| [Microsoft RLE](https://learn.microsoft.com/en-us/windows/win32/gdi/bitmap-compression) | RLE4 and RLE8 literals, runs and delta frames. |
| [Microsoft Video 1](https://multimedia.cx/video1.txt) | MSVC, CRAM and WHAM with 8-bit indices or RGB555, including skipped blocks. |
| [MPEG-4 Visual](https://github.com/OxideAV/oxideav-mpeg4video/tree/a45209db6ed403bf24e0ee6d86c20df18f476896) | Xvid, DivX 4–6 and other Part 2 streams. One 8-bit layer, headers in the stream format or video packets, display-order B pictures and up to four packed pictures per chunk. Reserved uncoded VOPs consume time without duplicating pictures. |
| [Microsoft MPEG-4](https://github.com/OxideAV/oxideav-msmpeg4/tree/3356db1226546f2bd72fa2b34b5d02e0c4c39e7c) | MP41, MP42, MP43 and DivX 3. The preceding I/P picture stays with the video reader until rewind. |
| Motion JPEG | Progressive pictures or paired fields in AVI1 order. The JPEG reader supplies default Huffman tables for abbreviated AVI frames. |
| YUV | YUY2, YUYV, UYVY, I420, IYUV and YV12 with tightly packed planes. |
| Cinepak, WMV2, WMV3 and WVC1 | The existing packet decoders handle the video payload. |

The reader follows the first `movi` list and [OpenDML](https://www.loc.gov/preservation/digital/formats/fdd/fdd000442.shtml)
`AVIX` continuations in order, including nested `rec ` lists. For a seek the first picture
anchors the clock. AVI 1.0 and OpenDML standard, [two-field](https://www.jmcgowan.com/odmlff2.pdf#page=14) or super indexes can then locate a keyframe, including across segments. The reader checks stream, offset and chunk size before jumping. Both field offsets must fall inside one video sample.
Reordered VOPs, palette changes, missing or invalid indexes and codecs requiring
reference history keep sequential decoding. Scalable MPEG-4 layers are unsupported.

`Movie::pcm` delivers the selected audio track (default zero, change with `select_audio`) as interleaved signed 16-bit
samples. The audio clock starts at the stream offset and advances by decoded
sample frames. The shared MPEG audio and AC-3 readers and
[Symphonia](https://github.com/pdeljanov/Symphonia/tree/6d533f26150953a882a6a111ebd13f0abf7129d5)
preserve decoder state across AVI chunks.

| WAVE format tag | Audio payload |
| --- | --- |
| `0001`, `0006`, `0007` | Unsigned 8-bit or signed 16-bit PCM, A-law and μ-law |
| `0002`, `0011` | 4-bit mono or stereo Microsoft ADPCM with standard coefficients and IMA WAV ADPCM |
| `0050`, `0055`, `2000` | MPEG Layers I–III and AC-3, including frames split across chunks |
| `0160`–`0163` | WMA v1, v2, Professional and Lossless through the same packet decoder as ASF |
| `00ff`, `1600`, `1601` | AAC-LC with AudioSpecificConfig and one raw access unit per chunk, or ADTS with one raw block per frame |

Unsupported audio formats fail when the audio worker opens the track.

The AVG32 `AviMovie` packet API retains its game-specific Cinepak policy.

## Recording

`avi_writer::AviWriter` accepts top-down RGBA with `push_rgba` and bottom-up BGRA
with `push`. The original `DibAviWriter` name remains available. `new` records
32-bit DIB frames. `mjpeg` records baseline JPEG at quality 1–100 and `wmv3`
records VC-1 Main Profile at quality 0–100. Compressed samples discard alpha.
Skipped positions produce empty chunks. The AVI index includes word padding in
offsets and excludes it from payload sizes.

`wmv_writer::WmvWriter::new_wmv3` writes the same WMV3 pictures in ASF at the
requested scale/rate time base. `WmvWriter::new` retains WMV2. WMV3 takes
even dimensions up to 4096 per axis. It uses 4:2:0 chroma, 8×8 integer
transforms and a picture-wide uniform quantizer. With prediction enabled, repeated
16×16 regions use a skipped P macroblock when the predictor matches. The
writer looks for exact matches at the same position and on eight compass
directions at distances of 2, 4, 8 and 16 pixels per axis. It writes one
motion vector for a displaced match and intra codes unmatched blocks. It
does not approximate residuals against the uncompressed reference.
AVI refreshes at least every five seconds. ASF callers can use `set_compression`
to choose the maximum keyframe spacing and soft video payload rate. The rate
controller adjusts the quantizer between pictures. It excludes ASF padding.

AVI can interleave one mono or stereo 8/16-bit PCM interval from `attach_pcm`.
Audio boundaries use the rational sample-to-frame ratio. ASF remains video only.
Both writers limit finalized files to 256 MiB. The caller owns the
recording worker, the frame snapshots and publication of the finalized bytes.

## CMV3, CMV5, CMV6, CMV7, CMV8 and CMV9

The shared decoder reads an indexed CMV stream through a seekable reader
and decodes JBP1, JBPD or JBPE into top-down RGBA. CMV3 stores independent
JBP1 pictures in raster MCU order. CMV9 retains an immutable
static base while dynamic blocks are decoded per picture. The runtime
passes the indexed Ogg subrange to its existing Vorbis decoder.

## WebM, VP8 and VP9

`webm` demuxes WebM (Matroska `DocType` `webm`/`matroska`) over a seekable
reader: EBML header, `Info` (timecode scale, duration), the first video
`TrackEntry`, and `SimpleBlock`/`BlockGroup` packets in sized or unknown-size
`Cluster`s. VP8 accepts alpha `BlockAdditions`. VP9 accepts profile 0 with
a fixed frame size. Laced video blocks and VP9 `BlockAdditions` fail explicitly.
The runtime handles audio on a separate worker.
Element headers are read through a 256 KiB buffer with a locally tracked
position, so archive-backed readers are not hit per byte. Header elements are
bounded to 1 MiB and blocks to 32 MiB.

VP8 decoding uses the crates.io `vp8-decoder` =0.1.2 (RFC 6386 reference port,
MIT OR Apache-2.0 with the RFC's BSD-3-Clause tables; notice in NOTICE.md).
VP9 uses `rusty_vp9` 0.2.1. Each coded picture in a packet is checked
against the track dimensions before decoding, including hidden references.
The decoder consumes all superframe components and emits the last displayable
picture. Standalone I420 uses BT.601 studio-range integer conversion to RGBA8.

The shared WebM path also accepts the single-stream, video-only LUCA MVT
wrapper. `Demuxer::mvt` exposes the visible and destination sizes separately.
The decoder applies the wrapper's studio-range BT.709 conversion and optional
left-hand alpha plane. Decoded metadata and frames use the visible dimensions.
The layer owner applies scaling and looping. Both streaming and in-memory
readers share these rules.

Validation (2026-11-18, Apple M5, release): `tests/webm.rs` decodes a
self-generated 64x48 libvpx clip (10 frames, small clusters) against an FFmpeg
RGBA oracle (max channel difference 1), checks rewind identity and truncated
input. Locally, three shipped Silverio Ragnarok movies (1920x1080 382 frames,
960x540 540 frames, 960x544 170 frames) matched FFmpeg's frame counts and its
libvpx frame 30/60 pixels within 1 level; 1080p decoding measured about
4.8 ms/frame from a file. Game movies are not part of the repository.
