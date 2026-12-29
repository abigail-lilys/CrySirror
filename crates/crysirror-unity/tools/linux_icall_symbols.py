# SPDX-License-Identifier: MPL-2.0
"""Locate candidate ICall addresses in the Linux x64 Unity 6000.7.0f1 player."""

import argparse
import re
import struct
from pathlib import Path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("player", type=Path, help="path to the matching UnityPlayer.so")
    parser.add_argument("pattern", type=re.compile, help="regular expression for Type::Method")
    args = parser.parse_args()
    data = args.player.read_bytes()
    # Same ELF64 relative relocation range used by native/bind/textcore_guest.rs.
    if (data[:6] != b"\x7fELF\x02\x01" or data[18:20] != b"\x3e\0"
            or len(data) < 0x1AE440 or b"6000.7.0f1" not in data):
        parser.error("expected Linux x64 Unity 6000.7.0f1")
    rel = {k: v for k, t, v in struct.iter_unpack("<QQQ", data[0x3D38:0x1AE440]) if t == 8}

    def is_name(p):
        return 0 < p < 0x800000 and b"::" in data[p:p + 153].split(b"\0", 1)[0]

    # A module stores a contiguous array of names followed by function pointers.
    for key, value in sorted(rel.items()):
        if not is_name(value):
            continue
        name = data[value:value + 160].split(b"\0", 1)[0].decode(errors="replace")
        if not args.pattern.search(name):
            continue
        start = end = key
        while is_name(rel.get(start - 8, 0)):
            start -= 8
        while is_name(rel.get(end + 8, 0)):
            end += 8
        functions = end + (8 if end + 8 in rel else 16)
        print(hex(key), hex(start), hex(end), hex(rel.get(functions + key - start, 0)), name)


if __name__ == "__main__":
    main()
