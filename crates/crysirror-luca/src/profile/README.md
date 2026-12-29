# LUCA opcode dictionaries

The ordered mnemonic lists in `opcodes.txt` use the following MIT-licensed
format references. The first token names a dialect. The following tokens
are indexed from byte zero, including the source's unknown markers.

* [LuckSystem at 8146592](https://github.com/wetor/LuckSystem/tree/8146592658f61cd4016464fa67da6348c6bbc3af/data)
  supplies the first eleven tables through `summerpocketsrb`. See
  [its license](LuckSystem.LICENSE) and the matching game/operator and
  data/base readers for string encodings and branch fields.
* [LucaSystemTools at d84738a](https://github.com/wetor/LucaSystemTools/tree/d84738a787619b77d5b8e49007b16ddbc0c6a74b/LucaSystemTools/LucaSystemTools/OPCODE)
  supplies the remaining eight through `tawl`. See
  [its license](LucaSystemTools.LICENSE) and ScriptReader.cs for the
  two earlier record headers. Comments and parameter annotations are
  excluded from the index. SP uses the newer table.

These are format tools. Their dictionaries identify records and do not
establish native runtime behavior. The adapter owns dispatch, host effects,
control flow and validation.
