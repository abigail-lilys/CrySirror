# 0050: Asynchronous, multithreaded execution across the entire engine

Status: accepted.

## Decision

All engine subsystems must participate in a shared asynchronous execution model.
This includes World/gameplay, rendering, resources, physics, animation, audio,
video, text, UI, scripts/native adapters, save/restore, tooling and MCP.
New capabilities must expose scheduling, readiness and lifetime boundaries;
placing only file reads on background threads does not satisfy this decision.

Async support does not require independent operations to mutate the same state
concurrently, nor every small function to return a Future. Ordering and thread
affinity must be explicit dependencies and short commit phases. They must not
be used as a permanent reason to exclude an entire subsystem from this design.
For example, a native interpreter executes its instructions in their original
order while suspending on a shared service operation; winit owns the platform
event loop while CPU preparation, GPU submissions and completion fences form
an asynchronous pipeline around it.

## Engine execution contract

1. Use shared, bounded executors/queues with capacity backpressure and explicit
   dependencies. No per-resource thread spawning or hidden unbounded queues.
2. Give each operation a client/generation identity and observable
   pending/running/ready/failed/cancelled state, as appropriate. Rust callers can
   await asynchronous results; script/tool bindings must provide equivalent
   completion semantics. ADR 0066 supplies bounded generated Promise bindings
   for mapped services; a polling-only API still needs its own completion plan.
3. Workers receive immutable snapshots or exclusively owned data. Stage changes
   as typed results/command buffers and validate ownership/generation at commit.
   Do not share mutable World/VM state behind a global lock as the architecture.
4. Build a frame dependency graph: input and logical updates, fixed simulation,
   animation/IK, spatial queries/culling, render extraction/preparation, GPU
   upload/encoding/submission and presentation. Run independent work in parallel;
   use bounded snapshots/buffers to overlap CPU preparation and GPU execution
   where dependencies permit. Preserve declared fixed-step/event ordering.
5. Keep expensive reads, decoding, compilation and cooking out of latency-critical
   event/presentation/audio paths. Use upload and completion budgets; a worker
   finishing a large model must not merely move the stall to GPU upload.
6. Cancellation, deadlines where applicable, errors, shutdown/drain and stale
   result rejection are part of the service contract. Cancellation is cooperative;
   never claim a blocking foreign/provider call can be forcibly interrupted.
7. Await dependency completion without blocking a worker on its own executor.
   Explicit synchronous adapters are limited to offline tools, initialization,
   controlled shutdown and documented compatibility transitions. A synchronous
   fallback is not completion of the asynchronous migration.
8. Keep task/executor/device handles and executable code outside project data
   and saves. Preserve capability roots, client isolation and original VM/save
   formats; unsupported operations fail visibly.

## Required subsystem migration

| Subsystem | Required asynchronous/multithreaded boundary |
| --- | --- |
| World, gameplay, AI, navigation | Dependency-aware simulation jobs, spatial/navigation jobs and immutable render extraction; deterministic commits |
| Physics | Background shape/mesh cooking and independent simulation/query work, with fixed-step barriers and event publication |
| Animation | Parallel sampling, blending, IK/retargeting preparation and ordered event/root-motion application |
| Renderer | Parallel CPU preparation/culling, budgeted asynchronous uploads, pipeline compilation, GPU submission/completion and frame overlap |
| 2D layers, Canvas, filters, transitions | Background preparation/composition work and retained scene snapshots; transitions wait on declared resource readiness |
| Resources | Scoped asynchronous reads, archive/decompression/decryption, decoding/import/cook, streaming/unload and revision invalidation |
| Audio | Streaming decode/DSP scheduling with bounded command/sample queues; real-time callback consumes ready data without blocking |
| Video | Asynchronous demux/decode, bounded video/audio queues, synchronized presentation, seek/cancel and teardown |
| Text and UI | Font loading, shaping/layout/raster/atlas preparation as jobs; ordered input/focus and short UI-state commits |
| Scripts and native VMs | Ordered interpreter execution with service suspension/resumption, off-thread compilation and typed owner-thread commits |
| Save/restore | Asynchronous staging/serialization/I/O/reconstruction followed by an atomic validated safepoint commit |
| Editor, authoring, MCP | Asynchronous import/build/inspection/capture/edit operations, cancellation/progress and live-session completion handling |

A serial owner-thread commit or fixed-step barrier
can remain after expensive/preparable work is scheduled appropriately.
