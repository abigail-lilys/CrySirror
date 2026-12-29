// SPDX-License-Identifier: MPL-2.0
use crate::{
    service::{HostServices, InputFrame},
    Result,
};
use alloc::{string::String, vec::Vec};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VmYield {
    BudgetExhausted,
    WaitUntil(u64),
    WaitForInput,
    Halted,
}

/// Live, single-client window scheduling after a completed VM step. Deadlines
/// use the simulation clock. Input, restore and unfinished host work can wake
/// the window earlier. Fixed-step hosts continue to own their stepping policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameSchedule {
    pub next_tick_ms: u64,
    pub redraw: bool,
}

/// A notice emitted by the world-video owner, not a task-completion decision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorldVideoNotice {
    /// A picture was actually published into this resource's surface.
    FirstPicture,
    /// The non-looping video decoder reached the end of its picture stream.
    /// An independent companion audio track may still be active.
    DecoderEof,
    /// The owner could not open or advance the video decoder.
    DecoderFailed(String),
    /// The resource descriptor was removed and its decoder lease dropped.
    Retired,
}

/// A port each original VM must implement inside its own source tree.
/// The data VM and independent original Siglus interpreter implement this port.
/// Device handles remain outside private logical state.
pub trait VmAdapter {
    /// A task-driven scene can retain its last picture between native callbacks.
    fn frame_schedule(&self) -> Option<FrameSchedule> {
        None
    }
    /// A native drawing callback has yielded before publishing its complete
    /// visual result. Internal resource captures may still use current logical
    /// state; a live presenter must retain its last completed frame meanwhile.
    /// User-facing modal/input waits must not hold this fence, since their UI
    /// needs presentation before the VM can continue.
    fn presentation_pending(&self) -> bool {
        false
    }
    /// True only during dormant boot/resource preparation, before ordinary VM
    /// execution. step with empty input may poll/prepare this phase, but must
    /// not execute normal game instructions after it becomes ready. Offline
    /// hosts can settle this dependency without replaying other clients/input
    /// or advancing simulated time. Window hosts keep polling normally.
    /// The sole native game window should start at actual monitor pixel size.
    /// This is a window-owner capability, not permission to synthesize a display.
    fn native_monitor_boot_requested(&self) -> bool {
        false
    }
    fn preparation_pending(&self) -> bool {
        false
    }
    fn engine_id(&self) -> &'static str;
    /// Opcode allowance per owner tick, independent of presentation cadence.
    /// Adapters with an explicit bounded worker quantum may request more than
    /// the default data-VM allowance; the host still caps admission.
    fn instruction_budget(&self) -> u32 { 1024 }
    fn snapshot_schema(&self) -> u32;
    fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        instruction_budget: u32,
    ) -> Result<VmYield>;
    /// Optional render-only hook after a changed world-video picture is
    /// published, before scene extraction. The index is the zero-based
    /// ordinal actually presented, not a revision, tick or time estimate.
    /// It can jump on seeks or go backwards on loops. Use this only for
    /// synchronous overlays (e.g. caption layers) using existing resources.
    /// Do not advance game state, change playback or queue asset/audio work.
    fn video_frame_published(
        &mut self,
        _host: &mut dyn HostServices,
        _name: &str,
        _frame_index: u64,
    ) -> Result<()> {
        Ok(())
    }
    /// Off by default. Opting in requires an instance-unique world-video
    /// request name, never reuse a stable label to distinguish incarnations.
    fn observes_world_video(&self, _request_name: &str) -> bool {
        false
    }
    /// This request owns a seekable MPEG input, not a whole-asset buffer.
    /// Only adapters with a known container and retained source opt in.
    fn streams_world_mpeg(&self, _request_name: &str) -> bool {
        false
    }
    /// Deliver a transport-only mailbox notice. Do not submit presentation
    /// or run scripts here; the adapter can consume it on its next step.
    fn world_video_notice(&mut self, _request_name: &str, _notice: WorldVideoNotice) -> Result<()> {
        Ok(())
    }
    /// Call only at an adapter-defined safepoint. Never serialize raw GPU handles.
    fn snapshot(&self) -> Result<Vec<u8>>;
    /// Implementations must validate before replacing live VM state.
    fn restore(&mut self, bytes: &[u8]) -> Result<()>;
    /// Visit client-relative immutable RGBA uploads that this VM's snapshot
    /// can reproduce through `restore_resources`. The host checks the paths
    /// against the client's live leases and the staged, content-addressed
    /// uploads. Worker publications and replaceable surfaces are ineligible.
    fn visit_snapshot_uploads(&self, _visit: &mut dyn FnMut(&str)) {}
    /// Rebuild immutable generated assets after validated restore, without
    /// advancing the VM. The supplied host rejects writes and scene mutations.
    fn restore_resources(&mut self, _host: &mut dyn HostServices) -> Result<()> {
        Ok(())
    }
    /// Bounded JSON diagnostics for inspection; an empty value means unavailable.
    fn diagnostics(&self) -> Vec<u8> {
        Vec::new()
    }
    fn export_original_save(&mut self) -> Result<Vec<u8>> {
        Err(crate::Error::Unsupported("original save export"))
    }
    fn import_original_save(&mut self, _bytes: &[u8]) -> Result<()> {
        Err(crate::Error::Unsupported("original save import"))
    }
    /// Opt in only when native import validates/stages all fallible work before
    /// committing. On error, logical VM state and queued host requests must be
    /// unchanged. Lets native savepoints work without claiming runtime snapshots.
    fn original_save_import_is_transactional(&self) -> bool {
        false
    }
    /// Create a detached original-save resource preparation at a native
    /// safepoint. No parse/I/O/host effects here: reserve worker capacity in
    /// the returned job when the restricted resource host is first polled.
    /// The live VM remains owned by its runtime until atomic commit.
    fn begin_original_restore(
        &self,
        _bytes: alloc::sync::Arc<[u8]>,
    ) -> Result<alloc::boxed::Box<dyn crate::native_restore::OriginalRestorePreparation>> {
        Err(crate::Error::Unsupported(
            "asynchronous original save restore",
        ))
    }
    /// The user asked to close the game (window close button, OS quit).
    /// An adapter whose game confirms or saves before closing returns `true`
    /// and halts on its own once the game agrees; `false` (the default)
    /// leaves closing to the host.
    fn request_close(&mut self) -> bool {
        false
    }
}
