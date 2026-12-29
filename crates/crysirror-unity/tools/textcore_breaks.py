# SPDX-License-Identifier: MPL-2.0
"""Build local TextCore test inputs from the caller's unpacked ICU 73.2 data.

The second package replaces the root line and word tables with two other
distributed tables so that ignoring a successful load changes test results.
--reference uses the system ICU on macOS as an independent break iterator.
"""
import argparse
import ctypes as c
from pathlib import Path
import random
import struct


def read_tables(path):
    src = path.read_bytes()
    size = int.from_bytes(src[:2], "little")
    header, body = src[:size], src[size:]
    if header[2:4] != b"\xda'" or header[8] or header[12:17] != b"CmnD\x01":
        raise ValueError("expected little-endian ICU common data")

    count, = struct.unpack_from("<I", body)

    def entry(i):
        return struct.unpack_from("<II", body, 4 + i * 8)

    tables = {}
    for i in range(count):
        a, b = entry(i)
        name = body[a:body.index(b"\0", a)]
        if name.startswith(b"icudt73l/brkitr/") and name.endswith(b".brk"):
            end = entry(i + 1)[1] if i + 1 < count else len(body)
            tables[name.split(b"/")[-1][:-4].decode("ascii")] = body[b:end]
    return header, tables


def pack(header, rules):
    keys = sorted(rules)
    buf = bytearray(4 + 8 * len(keys))
    struct.pack_into("<I", buf, 0, len(keys))
    for i, name in enumerate(keys):
        struct.pack_into("<I", buf, 4 + 8 * i, len(buf))
        buf.extend(f"icudt73l/brkitr/{name}.brk\0".encode("ascii"))
    buf.extend(b"\xaa" * (-len(buf) % 16))
    for i, name in enumerate(keys):
        struct.pack_into("<I", buf, 8 + 8 * i, len(buf))
        buf.extend(rules[name])
    return header + buf


def samples():
    yield from (
        "", "Hi", "ice-cream 2.0", "a.b", "1,234.56", "a\u0301 b",
        "🎈🕊️🧙🏿‍♂️", "a\r\nb", "x\u00a0y", "a@example.net",
        "A12:bar", "ab.cd 1.2", "x\u200by", "abc/def", "中文日本語",
        "東京です。", "ภาษาไทย",
    )
    rng = random.Random(26)
    letters = "abcd.ABC 019,\u0302#^<>='\"!?_-()/$%:;\u00a0\n\r\t\u200d\u200b😀🇯🇵🔥⏰\u2028\u2029\u00ad"
    for _ in range(512):
        yield "".join(rng.choices(letters, k=rng.randint(1, 74)))


def vectors(path, rules):
    lib = c.CDLL("/usr/lib/libicucore.A.dylib")
    iterator = lib.ubrk_openBinaryRules
    iterator.argtypes = [c.c_char_p, c.c_int32, c.c_char_p, c.c_int32, c.POINTER(c.c_int32)]
    iterator.restype = c.c_void_p
    lib.ubrk_next.argtypes = [c.c_void_p]
    lib.ubrk_next.restype = c.c_int32
    lib.ubrk_close.argtypes = [c.c_void_p]
    lib.ubrk_close.restype = None
    with path.open("w", encoding="ascii") as out:
        for name, raw in sorted(rules.items()):
            off = int.from_bytes(raw[:2], "little")
            length, = struct.unpack_from("<I", raw, off + 8)
            rule = raw[off:off+length]
            for text in samples():
                units = text.encode("utf-16-le")
                error = c.c_int32()
                handle = iterator(rule, len(rule), units, len(units) // 2, c.byref(error))
                if not handle or error.value > 0:
                    raise RuntimeError(f"ubrk_openBinaryRules {name} status {error.value}")
                try:
                    breaks = [0]
                    while (k := lib.ubrk_next(handle)) != -1:
                        breaks.append(k)
                finally:
                    lib.ubrk_close(handle)
                print(name, units.hex(), ",".join(map(str, breaks)), sep="\t", file=out)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--reference", action="store_true")
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    header, tables = read_tables(args.source)
    for name, line, word in (("small", "line", "word"), ("variant", "line_loose", "word_POSIX")):
        rules = {"char": tables["char"], "line": tables[line], "word": tables[word]}
        (args.output / f"{name}.dat").write_bytes(pack(header, rules))
        if args.reference:
            vectors(args.output / f"{name}.dat.tsv", rules)


if __name__ == "__main__":
    main()
