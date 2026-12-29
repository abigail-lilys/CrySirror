---
name: crysirror-memory-management
description: Review allocation budgets, async resource ownership, or GPU lifetimes.
---

# Memory budgets

Check peak allocations during loading and replacement, including pending GPU
work. Use the target's actual allocation limits and the
[memory contract](../../../docs/MEMORY_MANAGEMENT.md).

- [PS Vita](../../../platform/psv/PLATFORM.md) has separate main RAM and CDRAM.
  Check the [player heap](../../../platform/psv/player/src/main.rs).
- [Switch](../../../platform/switch/PLATFORM.md) shares memory across CPU and GPU.
  Available memory depends on launch mode.
