# Native engine developer references

Each reference contains the native ABI, dispatch/return and wait contracts, shared-service mappings, implementation tables, subselectors and dynamic routing rules.

| Engine | Reference | Opcode / API entries | Selector / conditional rules |
| --- | --- | ---: | ---: |
| Circus | [circus](circus.md) | 753 | 1357 |
| PROTOTYPE LUCA System | [luca](luca.md) | — | — |
| AliceSoft System 4 | [system4](system4.md) | 616 | 471 |
| AliceSoft System 3.5 to 3.9 | [system35](system35.md) | — | — |
| AliceSoft System 1 to 3.0 | [system3](system3.md) | — | — |
| elf AI5WIN and AI6WIN | [ai5win](ai5win.md) | — | — |
| RealLive | [reallive](reallive.md) | 1504 | 318 |
| AVG32 | [avg32](avg32.md) | 297 | 167 |
| CatSystem2 | [catsystem2](catsystem2.md) | 732 | 868 |
| Majiro | [majiro](majiro.md) | 458 | 193 |
| NScripter | [nscripter](nscripter.md) | 341 | 96 |
| QLIE | [qlie](qlie.md) | 701 | 738 |
| System-NNN | [system-nnn](system-nnn.md) | 120 | 630 |
| SugarPot | [sugarpot](sugarpot.md) | 184 | 451 |
| WillPlus / AdvHD | [willplus](willplus.md) | 519 | 74 |
| Aoi / AGS | [aoi](aoi.md) | 47 | 63 |
| KiriKiri / TJS2 / KAG | [krkr](krkr.md) | 1459 | 1310 |
| N-System | [nsystem](nsystem.md) | 134 | 128 |
| CMVS | [cmvs](cmvs.md) | 1547 | 1415 |
| SRPG Studio | [srpgstudio](srpgstudio.md) | 157 | 0 |
| LiveMaker | [livemaker](livemaker.md) | 235 | 0 |
| Artemis / pf8 | [artemis](artemis.md) | 218 | 6 |
| Bishop / BSXX | [bishop](bishop.md) | 638 | — |
| Pasture (Prison / cabi) | [pasture](pasture.md) | — | — |
| YU-RIS / ERIS | [yuris](yuris.md) | Unknown | — |

The Artemis row is hand-synced: `tools/native_api_inventory.py` fails at the
upstream baseline (CMVS dispatcher assertion), so no regenerated row exists
(Ω ruling 2026-12-05). Its 218 entries are the adapter's contract table
(146 native tags + 49 `CLua` methods + 23 `.ast` commands); the 6 selector
rules are the names present in both the native catalogue and `tags.*` whose
precedence decides execution.

Bishop's row is hand-synced: `tools/native_api_inventory.py` fails at the
upstream baseline (CMVS dispatcher assertion), so no regenerated row exists
(Ω ruling 2026-12-05). The 638 entries are the 02.1 static denominator: 580
distinct `op 0x60` immediate targets + 53 variable-operand records + 5 named
host names/expression operators, with 3 `Handled`. No selector table is
claimed for it, so that column stays `—`; the rows live in
`crates/crysirror-bishop/src/system.rs`.

The Pasture row is hand-synced: `tools/native_api_inventory.py` fails at the
upstream baseline (CMVS dispatcher assertion), so no regenerated row exists
(Ω ruling 2026-12-05). The format layer keeps no native dispatch table of its
own; the title archive's tables live in `crates/crysirror-pasture`.

## Status

| Label | Meaning |
| --- | --- |
| Handled | Executable source branch present. Parameter restrictions remain in the row and linked handler. |
| Partial | The branch includes an explicit unsupported/unimplemented path. |
| Unsupported | The branch explicitly rejects execution. |
| Original no-op | Confirmed empty entry in the recorded native dispatch catalogue. |
| Empty handler | Empty source body without original no-op evidence. |
| Decode only | An operand/name catalogue entry with no extracted execution route. |
| Unreviewed | Known native catalogue entry whose execution route needs review. |
| Open | Unfinished native syscall contract. |
| Continuation | Bytecode continuation record, not a separate VM operation. |
| Parameterized | Native registration accepts a caller-supplied name; this is an open name pattern, not one fixed builtin. |
| Guard / allowlist | A native dispatch predicate; execution belongs to the caller. |
| Return only | The branch returns a boolean/optional result; its caller defines pending/forward semantics. |

Pasture titles have no script carrier (the implemented `Prison` archive has
none), so its reference carries no opcode or selector table: the porting
inventory there is the behaviour list in §4 (27 rows), not a dispatch census.

Counts are table entries, not an upstream completeness percentage. Modules, class receivers, profiles and subcommands have separate namespaces. Unknown native totals remain unknown.

Siglus, BGI, SoftPAL and RFVP use the [upstream-version and local-change table](../INTEGRATED_ENGINES.md).

Regenerate after dispatch changes:

```sh
python3 -m pip install -r tools/requirements-native-api.txt
python3 tools/native_api_inventory.py
python3 tools/native_api_inventory.py --check
```

## Maintenance and coverage

The text above the generated marker in each reference is maintained by developers. The generator rebuilds explicit dispatch tables and selector/conditional rules from production Rust source, including default branches. Update the ABI and service contract when changing a dispatcher.

Coverage includes matched opcode/module/export tables, native selector expressions and conditional name/opcode routes. Serialized save-value kinds, opcode layout catalogues already listed in the opcode tables, decompilers and test modules are excluded from selector counts. Rust pattern counts and aliases are not native operation totals. Parameterized registrations retain their receiver expression; game-defined macros/functions have no fixed built-in denominator.

`Handled` reports a source implementation, not a semantic-parity certificate. `—` means no explicit rejection was found in that branch. Validation is recorded separately in each reference; neither table generation nor source inspection is a game or platform execution result.
