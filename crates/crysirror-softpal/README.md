# SoftPAL integrated runtime

Mode: `integrated`. CrySirror registers `softpal` and uses `pal-vm`
with `host-storage, host-audio, host-gpu` on Windows, Linux and macOS.
Desktop detection and playback use the asset, script and VM crates from softpal-rs. Other platforms retain the workspace port.

The session uses the upstream per-update script budget. The worker renders into a host texture and can use the software compositor when a GPU is unavailable.

See the [desktop update procedure](../../docs/INTEGRATED_ENGINES.md) and
[retained source provenance](UPSTREAM.md).

## Optional Vita output

`vita-gxm` retains the original GXM scene driver, its borrowed scene ABI and
vita2d's existing GXP programs. It is off by default. See the
[native output contract](native/vita/README.md) for ownership and dependencies.
The source and build wiring are present; a complete CrySirror console session
has not been connected or validated by this import.

## Optional network resources

`nfs` and `smb` are off by default. The desktop forwards its matching features.
The session worker receives the existing client-scoped storage capability and
performs resource reads there; the host event loop never reconnects or reads
native resources during a VM tick. Native file cursors share bounded block
caches without staging game data. Save data remains in the local user root.
Network gameplay and latency were not exercised against a real server in this
change.
