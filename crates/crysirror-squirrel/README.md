# Squirrel host interpreter

The Rust VM compiles Squirrel source and reads or writes Squirrel 3.2
and Win32 Squirrel 2.2.4 closures. The 2.2.4 format follows the KiriKiri
plugin in kirikiri2 at `dec49af97e174d31059c3ccd7efc700ba3c6b788`,
including 32-bit integers, UTF-16 strings and reversed envelope tags on
big-endian export. That format cannot preserve mutable captured slots.
KiriKiri selects `with_utf16_strings` for indexing and iteration. The
default session retains byte offsets. Each session owns its root table, traced heap and cooperative task
stacks. Suspended frames keep their captures and arguments alive between
host calls. Rendering, storage and audio remain outside this crate. Host
callbacks can exchange typed values through `with_exports`.
A host can bind a constructor and provide fields for each instance.
The session retains the receiver ticket outside the guest's slot table.
`invoke_typed`, `receiver_slot_export` and `step_typed` preserve live receiver
and function references inside arrays and tables. The legacy JSON interface
rejects receiver references. Ordinary table keys cannot create a reference.
Scripts have no direct filesystem, process or device access.

| Limit | Boundary |
| --- | --- |
| Source | 4 MiB and 262,144 tokens |
| Closure stream | 8 MiB, checked scalar widths and endian tags |
| Heap | 65,536 object identities and 524,288 slot units |
| Execution | Caller-supplied instruction budget and 128 call frames |
| Results | Depth below 48, 8 MiB and 16,384 values |
| Closures | 16,384 retained identities per session |

The reference compiler in `vendor` comes from Squirrel
`f9267f2f2a9afa1face89d8ea078c686331e30d1`. See `vendor/ORIGIN`
and `vendor/COPYRIGHT`. Only tests with the `native-reference` feature
use the C++ bridge to produce independent bytecode fixtures.
