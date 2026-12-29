# ADR 0107 — Select console engine images on demand

**Accepted.** Split packages are opt-in on PS Vita and Switch. The default
build links all configured engines. In-process modules require a separate
qualification decision for each target.

## Context

The default [console player](../../crates/crysirror-console-player/Cargo.toml) links
engine implementations into the player image. [Session dispatch](../../crates/crysirror-console-player/src/session.rs)
already creates only the selected game session. However, the
[adopted path](../../crates/crysirror-console-player/src/adopted.rs) builds the
adapter registry even for the launcher. References to factories, probes and
decoders can keep unused engine code and static data reachable at link time.
Selecting a VM later cannot remove these segments from the executable.

## Decision

Use a launcher and separately linked player executables for split packages.
After selection the system replaces the launcher with one executable containing
the required engine factories. Each executable links the same host services.
This duplicates shared code on disk, but avoids keeping the launcher and game
hosts alive together. Desktop packaging stays unchanged.

## Engine coverage

Apply the same selection rule to every [registered factory](../../crates/crysirror-launch/src/core.rs)
in both [ADR 0102 integration modes](0102-engine-adoption-and-runtime-integration.md).
The host retains control of storage, workers, rendering and output devices.
Each new registration must declare its engine ID at compile time. Gate its
validators and native session entry points with the same ID. The launcher
keeps detection and the built-in script VM. Shared probes and decoders may
still pull dependencies into the build. Inspect the linked image for
unselected VM factories and session entry points.

The packager exposes every registered factory with two explicit exclusions.
Flash is excluded by the console target configuration. Unity requires the
experimental `unity-player` feature and is excluded from the package catalog.
The [packager](../../tools/console_images.py) derives the selectable IDs from
the registry. Its `--list` output is authoritative for each build. Keep
[coverage tests](../../tests/test_console_images.py) aligned with any exclusions.

## Selecting and starting an image

The [launcher](../../crates/crysirror-console-player/src/images.rs) matches
the selected game's exact set of native engine IDs against the catalog
compiled into the [split package](../NATIVE_PACKAGING.md#console-engine-images).
Only the trusted package supplies executable paths. Resolve aliases and remove duplicates
before matching. A project requiring both KID and Leaf needs a single
`kid+leaf` image. A script-only project runs in the launcher. Missing or
ambiguous matches fail visibly. A single-use record carries the game ID and
expected profile. The receiver resolves the ID against installed directories
and repeats detection before opening the game. No Rust object crosses images.

On Vita the session owner joins the audio worker before starting the selected SELF with
[`sceAppMgrLoadExec`](https://github.com/vitasdk/vita-headers/blob/master/include/psp2/appmgr.h).
On Switch [`envSetNextLoad`](https://github.com/switchbrew/libnx/blob/master/nx/include/switch/runtime/env.h)
requests the next NRO before the shell's normal teardown. If the loader lacks
next-load support, report the required NRO for direct launch and leave no
pending selection. Switching games starts a fresh session and incurs a cold
start. Save roots and the persistent game selection survive replacement.

## Conditions for in-process modules

System image replacement avoids relocating a second Rust runtime, setting
up its thread-local storage and unloading live code. A portable Unix `.so`
loader is outside the console contract. Before adopting
[VitaSDK user modules](https://github.com/vitasdk/vita-headers/blob/master/include/psp2/kernel/modulemgr.h)
or [libnx NRO loading](https://github.com/switchbrew/libnx/blob/master/nx/include/switch/services/ro.h),
verify service access, package permissions, relocation, imports, thread-local
storage, initialization and teardown in the actual launch mode.

Load executable code only from a trusted player package. Game data may identify
an engine but cannot supply a module path. Check target, build, ABI and service
compatibility before session creation. Reject missing, ambiguous or incompatible
engines visibly. Bind before [App initialization](0004-object-model-and-lifecycle.md).

Use versioned, size-checked C ABI tables, fixed-width values, scoped opaque
handles and bounded buffers with explicit release functions. Each side frees
its own allocations. Keep Rust trait objects, ownership types, unwinding and
device pointers inside their owning component. Keep loader and FFI code out of
core and compat. Saves contain only logical state.

The session owner holds the module until the last consumer finishes. On exit,
switch or partial startup failure, stop admission, route new audio pulls to
silence and wait for in-flight callbacks. Cancel and join workers, drain PCM,
presentation and GPU completions, then destroy sessions and registrations while
their code is still mapped. Replacing the audio function pointer alone leaves
an earlier caller free to enter the old code. Release the image before loading
the next game. Suspend retains the session. If quiescence or safe unload cannot
be proven, keep the image pinned and require player restart before switching.

## Qualification and trade-offs

Evaluate each engine profile independently on each target. Catalog inclusion
establishes only that the profile can be requested. Verify release compilation
and packaging, launcher handoff and game execution separately. Direct launch
exercises the runner alone. Distinguish emulator results from hardware results.

Compare the all-engine player, direct launch of the selected image and launch
through the split package with identical release settings, game, scene and
system launch mode. Include an in-process backend when evaluating one. Inspect
loadable segments including zero-fill separately from package size. Measure
free memory at launcher idle, peak during load and scene changes, steady play
and after repeated switches. Include staging, relocations, duplicated libraries,
stacks and pending GPU work. Record cold start time and check failure recovery,
suspend/resume and save compatibility.

Follow the [memory contract](../MEMORY_MANAGEMENT.md). On [Vita](../../platform/psv/PLATFORM.md)
track reserved heap, heap use, free user memory, CDRAM and contiguous allocations
separately. On [Switch](../../platform/switch/PLATFORM.md) count shared CPU/GPU
backing once per launch mode. Change the default on a target only when the
candidate passes the required engine and launch paths on hardware,
improves measured headroom over the all-engine build, fits the peak budget and
releases resources safely. Use the selected static build to quantify loader
overhead. File size alone cannot establish savings.
