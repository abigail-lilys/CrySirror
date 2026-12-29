# ADR 0072: worker-prepared media PCM and bounded decoder lifetimes

Status: accepted.

## Decision and ownership

Media decoders previously converted their i16 audio to a WAVE byte buffer on a
worker, then submitted encoded audio for the owner to reopen and decode. Replace
that round trip with the shared core `PcmAudio` resource and
`AudioRequest::PlayPcm`. Native VMs still issue only Media/audio service requests;
no generic audio implementation moves into an adapter.

`PcmAudio::new` validates the rate (8–192 kHz), nonempty frame count (at most
16,777,216), and finite stereo samples within ±16. Validation and conversion to
shared immutable storage belong on the preparing worker. Publication clones an
Arc and installs ordinary mixer controls; it does not scan samples or open a
codec. `PcmAudioInfo` reports rate, frame count and sample bytes without exposing
samples or ownership receipts. PCM/leases are derived resources, never save data.

`crysirror_audio::pcm::PcmBuilder` incrementally converts interleaved i16 input,
validating complete frames and a caller-selected bound. Mono is duplicated;
multichannel input keeps the first two channels, matching the previous shared
WAVE decoder. This is not a surround downmix. Normalization remains /32768,
including the signed extrema. `decoder::open_pcm` supplies bounded copies and
constant-time exact seek over that immutable resource. It does not inherit the
shorter resident SFX Clip limit. These APIs work independently of any VM or movie.

`ChannelAudio::submit(PlayPcm)` uses existing scoped channels, gain, decode gain,
rate, pan, bus, looping, start offset and fades. It cancels superseded preparation
through the existing channel control path. Already prepared PCM needs no further
worker admission. Existing encoded/offline `Play` and native `PlayAsset` retain
their explicit contracts. This is a Rust enum extension, not a JS sample-array
upload API or new native opcode mapping.

## Media task boundaries

`MediaManager::play` validates logical options/capabilities and admits workers.
Workers open the client-authorized asset, query length and read through shared
AssetIo. Audio and video share one lazily opened capability/error via OnceLock,
but own independent seek cursors. Replay reuses that capability. The owner only
polls bounded queues and publishes frames/PCM. Missing/open failures now arrive
as Loading → Failed background errors, rather than synchronous open failures
from play; invalid options/authority/admission still reject immediately.

Reserve decoder-worker leases before spawning either worker. The default limit
is 16 starting/live worker reservations (8 resources × 2). Stop/replacement drops
receivers and requests cancellation without joining. A provider call already
blocked cannot be preempted: its lease remains held until the worker actually
exits. Replacements exceeding capacity fail before replacing the current slot.
This prevents repeated replacement from spawning unbounded orphan workers.
A loop-restart admission failure marks the resource Failed and retains emitted
audio controls, including the prior voice Stop, for the next owner drain.
Dedicated streaming video threads retain their existing queue backpressure;
they do not consume TaskPool jobs that would wait while sending full queues.
Inspection reports `decoder_worker_reservations`, not measured CPU utilization.

Media decodes a full track with separate bounds of 33,554,432 interleaved
input samples and 16,777,216 stereo output frames. This permits both channels
of a stereo track up to the PCM frame limit. The shared 128 MiB reservation
counts the builder's stereo samples. PCM takes ownership of the boxed sample
buffer and its receipt. Cloning the Arc shares both across queued updates,
resource Stop and live mixer references. The last consumer releases the lease.
Allocator spare capacity, temporary reallocations, decoder chunks and provider
storage are outside this sample accounting. Concurrent tracks can exhaust the
shared budget before the frame limit. Longer movies need bounded streaming.

PTS alignment, late-start frame skipping, pause, EOF and loop clocks retain their
existing policy. `audio_started` denotes an emitted playback update, not measured
audio-device latency. Existing media snapshots remain unsupported.
