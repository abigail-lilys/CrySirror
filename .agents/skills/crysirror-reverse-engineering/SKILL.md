---
name: crysirror-reverse-engineering
description: Trace native engine behavior, ABI, opcodes or formats from the original program.
---

# Original-engine analysis

- Check the matching build's dispatch and helper code. Distinguish observed
  behavior, intentional no-ops, inference and unknowns.
- Keep [native mappings](../../../docs/native-api/README.md) beside the source.
  Record the profile, receiver, opcode, subselector, operand widths and PC units.
- Keep originals read-only and analysis databases outside the game folder.
  Keep game data, private paths, keys and dumps private.
