# Native application packages

## Pre-release downloads and CI retention

A successful default-branch [Build workflow](../.github/workflows/build.yml)
updates the [rolling pre-release download page](https://github.com/xmoezzz/CrySirror/releases/tag/pre-release).
Manual builds on the default branch can publish too; pull requests and other
branches do not publish. All required build jobs must succeed first.

The page contains Linux x86_64, Windows x86_64 and macOS arm64 CLI packages,
a Web ZIP, a PS Vita VPK and a Switch NRO, plus SHA-256 checksums and source
commit metadata. The macOS CLI is not notarized. Android and iOS remain
separate packaging routes below. Only the `pre-release` release/tag is replaced;
versioned releases are preserved. Builds contain no user game data or fonts.

Intermediate package artifacts expire after one day and are deleted immediately
after a successful transfer to the release. Build timings expire after three
days. Downloading a release does not use the Actions cache.

Dependency caches retain compressed Cargo downloads and Git object databases,
not unpacked registry sources, Git checkouts or entire target trees. Linux/macOS
keep compiler-object caching with sccache. Windows uses direct rustc and a short
build path because its sccache wrapper exceeds the process command limit. Older
dependency-cache generations are pruned after publication. Console Docker cache
metadata lives in the published GHCR images using inline caching, rather than
consuming Actions cache space.

GitHub includes 10 GiB of Actions cache per repository, separate from artifacts
and packages; older entries are evicted at the configured limit and unused
entries expire after seven days. The workflows do not increase the repository's
paid cache limit. See [GitHub cache limits](https://docs.github.com/en/actions/reference/workflows-and-actions/dependency-caching#usage-limits-and-eviction-policy).

## Console CI images

The build workflow uses CrySirror-owned GHCR images:

| Target | Image | Build definition |
| --- | --- | --- |
| PS Vita | `ghcr.io/xmoezzz/crysirror/psv-build` | [Dockerfile](../platform/psv/docker/Dockerfile): VitaSDK, libvita2d, cargo-vita and nightly with rust-src. |
| Switch | `ghcr.io/xmoezzz/crysirror/switch-build` | [Dockerfile](../platform/switch/docker/Dockerfile): devkitA64, libnx, deko3d, uam, host image tools and stable/nightly Rust. |

The [image workflow](../.github/workflows/console-image.yml) hashes each
Dockerfile, reuses the corresponding image when present, and otherwise builds
and publishes it using the repository's `GITHUB_TOKEN`. VPK/NRO jobs consume
that exact hash tag, not `latest`. Changing a toolchain or SDK recipe requires
updating its Dockerfile; keep the build workflow's Rust pin in sync. A manual
image workflow run can prepare either environment ahead of the next build.

The recipes follow Siglus's console build-environment approach; their source
blob identities are recorded in the Dockerfiles. CrySirror does not consume
Siglus's published images. Build contexts contain only tooling definitions,
not game data, fonts or proprietary SDK modules. CI builds and packages; it
does not run tests, games or emulators. Image publication alone does not
establish a successful player build or device compatibility.

## Apple and Android frontends

Compilation, packaging, signing and device behavior are separate
results. Native save reconstruction follows
[ADR 0099](adr/0099-staged-original-save-restore.md).

CrySirror's native application frontends use the shared player library and
`crysirror-mobile` C/JNI boundary. `crysirror-desktop` still supplies the
`crysirror` CLI; its reusable library is named `crysirror_player`.

`platform/apple` contains a SwiftUI folder chooser and native CAMetalLayer
views for macOS and iOS. `platform/android` contains an Android folder importer
and SurfaceView frontend. All application icons come from `icon/crysirror.svg`
and its existing PNG exports. No Siglus icons, game files or system fonts are
included in the packages.

The packaging structure was informed by the owner's Siglus project at commit
`256c398e06fbcbae8e956eb046c831b3d6c8a593` (MPL-2.0), inspected in the local
Cargo reference checkout. The frontends here are CrySirror host implementations;
they do not link that project's game launcher or renderer.

## Local builds

Run from the workspace root. Apple builds require Xcode and XcodeGen. Android
builds require Cargo NDK, an Android SDK/NDK, Gradle 9 and Java 17. Installed
Rust targets must match the command. The helper uses the existing Cargo
`target` directory and builds Release configurations.

```sh
python3 tools/package_platform.py macos
python3 tools/package_platform.py ios-sim
python3 tools/package_platform.py ios
python3 tools/package_platform.py xcframework
python3 tools/package_platform.py android
# Optional Android emulator ABI:
python3 tools/package_platform.py android --abi x86_64
```

`--skip-rust` packages already-built native libraries. Android defaults to
`arm64-v8a`; the optional x86_64 target is a separate native build. No emulator
or Simulator is launched by these commands.

Outputs:

- macOS: `target/platform/apple/Build/Products/Release/CrySirror.app`, with an
  embedded dylib and local ad-hoc signature.
- iOS Simulator: `target/platform/apple/Build/Products/Release-iphonesimulator/CrySirror.app`.
- iOS device: `target/platform/apple/Build/Products/Release-iphoneos/CrySirror.app`.
- Reusable iOS library: `platform/apple/Vendor/CrySirror.xcframework` (arm64
  device and arm64 Simulator slices).
- Android: `platform/android/app/build/outputs/apk/release/app-release-unsigned.apk`.

Device iOS apps and Android APKs require the owner's signing configuration
before installation/distribution. The helper does not look up signing identities,
provisioning profiles or passwords. The macOS output is a host-architecture app;
it is not a universal binary. No game assets are bundled.

## Ownership and storage

A session owner thread creates and owns the Runtime, native adapters, shared
wgpu renderer and shared audio host. Frontend callbacks update one bounded
mailbox containing latest dimensions/pointer/held buttons and accumulated press
edges. Resource/composition/render-extraction tasks retain their existing shared
worker boundaries. A session status response reports loading, running, failed or
stopped. Boot failures and unsupported VM operations are visible to the launcher.

The C boundary accepts a retained CAMetalLayer or ANativeWindow. `start` and
`attach` return a Surface generation. `detach(session, generation)` waits until
that particular view is no longer used; a late detach cannot remove a successor.
The Runtime, VM, GPU device/renderer, resource caches and frame counter remain
owned by the same session while its native view is absent. `destroy` stops and
joins the complete session. Android's factory owns an acquired NDK window lease
and drops it after its Surface; Apple retains its layer until detach returns.
Session IDs are opaque integers, never VM or GPU pointers.
The renderer crate does not depend on UIKit, Android views or winit.

Apple file selection balances security-scoped URL access for the duration of
the selected source. Android keeps a library of selected games. For an external-storage
document tree it probes a readable canonical path within the selected volume.
Other providers and inaccessible paths use a bounded provider copy into a
temporary app directory. A completed import is renamed into the library.
Saves use a separate directory per project. Existing imports retain their
original save directory. Apple selection lasts for the current launch.

Boot/archive completion polling and GPU initialization check cancellation before
continuing; detaching during archive preparation does not wait for that
preparation to finish because the view has not been acquired by the owner yet.
The instance registry is not held while waiting for Surface retirement.

The host supports touch/pointer clicks, right-click/menu, basic hardware keyboard
buttons, resize, suspend/resume and native close requests. Android bridges committed IME text
and backspace to the focused engine text field. VM-requested platform file
dialogs and clipboard UI remain separate host work. Android Surface recreation and
Activity recreation within the same process reconnect the existing session. Per-holder
session/generation bindings prevent callbacks from removed views affecting a
new game or view. Apple representable-view recreation likewise detaches and
reattaches without restarting the VM. Background/no-Surface periods suspend
simulation/audio, clear held buttons, and reset elapsed time on resume. Runtime
state is retained in process memory; this does not persist a live VM across OS
process death. Original native save operations remain adapter-owned. Native VM API coverage is the
same adapter coverage as the desktop; packaging does not establish compatibility
with every game. iOS code-signing policies can impose additional restrictions on
native plugins; no arbitrary external plugin code is loaded by this frontend.

## Native text encoding

The launcher probes the selected game's native adapter and exposes only its
existing override choices. `auto` leaves the adapter's default/detection policy
unchanged. The same policy is available to the CLI:

```sh
./target/release/crysirror play /path/to/game --nls gbk
```

| Adapter | Choices | Native configuration |
| --- | --- | --- |
| RealLive | sjis, gbk, big5, utf8, western, korean | encoding |
| AVG32 | sjis, gbk, big5, utf8 | encoding |
| RFVP | sjis, gbk, utf8 | nls |
| SoftPAL | sjis, gbk, utf8 | nls |
| NScripter | sjis, utf8 | encoding |
| BGI | sjis, gbk | gbk boolean |

Other adapters expose no override through this host yet. Their own Unicode or
native parsing rules remain in force. No global byte conversion is inserted
between the VM and resources. RealLive retains its per-scenario RLdev metadata
precedence; SoftPAL's separate native `lang` setting is not changed by `nls`.
Unsupported choices fail before VM construction. Encoding overrides change
runtime/snapshot configuration without relocating native save directories.

ABI declarations and ownership requirements are in
[`platform/include/crysirror.h`](../platform/include/crysirror.h).

Platform references:
[Apple security-scoped file imports](https://developer.apple.com/documentation/swiftui/view/fileimporter%28ispresented%3Aallowedcontenttypes%3Aoncompletion%3A%29),
[Android document tree access](https://developer.android.com/training/data-storage/shared/documents-files).

## Console seams

PS Vita and Switch share an SDK-free host contract, with separate native device
drivers and player/package source. See
[`platform/psv`](../platform/psv/README.md) and
[`platform/switch`](../platform/switch/README.md), the
[memory contract](MEMORY_MANAGEMENT.md) and their platform characteristics.
Source implementation, package compilation, emulator behavior and physical
hardware validation remain separate evidence for each session/backend.

### Console engine images

The default builds include all configured engines. To build an opt-in
[split package](adr/0107-console-engine-modules.md), run the following from
the repository root with the corresponding console toolchain installed.

```sh
python3 tools/console_images.py psv --list
python3 tools/console_images.py psv kid leaf luca
python3 tools/console_images.py switch kid leaf luca
```

Each argument selects a separately linked player image. For a project that
uses both KID and Leaf clients, also request `kid+leaf`. The built-in
`crysirror-script-v1` client needs no image. `cm3d2` includes `com3d2` and
`entisgls` includes `entisgds`.
The list describes selectable factories. Device support still depends on
the adapter and its required platform services and shaders.

Install `target/console-images/crysirror-psv.vpk` as one package. On Switch,
extract `target/console-images/crysirror-switch.zip` at the SD root and run
`switch/CrySirror/crysirror.nro` from a loader supporting next-load requests.
Keep the packaged `engines/` directory together with the launcher. Use only
trusted packages. Game folders remain under `games/`.

The launcher selects one image and exits. The image takes the pending game
selection once, leaving `selected-game` and the normal save roots unchanged.
Start subsequent games from the launcher. Missing images, mismatched
selections and unavailable switching services report an error. A Switch
loader without next-load support can run `engines/kid.nro` directly with
one installed KID game or its folder name in `selected-game`. The other
engine NROs follow the same rule.

The packager reports loadable segment bytes for each image. Compare this
with the platform logs at boot, open and frame 60. The Switch process
counter includes reserved backing. On Vita the kernel's free domains and
available space inside newlib's heap are distinct.
