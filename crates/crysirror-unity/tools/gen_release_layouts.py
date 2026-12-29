#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Extract standalone serialization fields for the Unity 5–6 reader.

Usage: python3 gen_release_layouts.py /path/to/lzma.tpk > release.tsv
Input is UnityPy's versioned TypeTreeDumps database. See layouts/README.md.
Only class IDs, field types, names, ordering, sizes and alignment survive.
No editor trees, method bodies or assets are needed by the player.
"""
import hashlib
import io
import lzma
import struct
import sys
from pathlib import Path

SOURCE = "16f1f8b809d1cd3bc3aeebf0cd43ecd3690b326a7a88b2273e57bcd83f5df608"
# Classes a player build can contain. Script fields (114) must always come
# from the application.
CLASSES = (
    1, 4, 5, 11, 12, 13, 15, 19, 20, 21, 23, 26, 28, 29, 30, 33, 41, 43, 45,
    47, 48, 49, 50, 54, 55, 58, 59, 60, 61, 62, 64, 65, 66, 68, 70, 72, 74, 75,
    76, 78, 81, 82, 83, 84, 86, 87, 89, 90, 91, 92, 94, 95, 96, 98, 102, 104,
    108, 109, 111, 115, 116, 117, 119, 120, 121, 122, 123, 124, 126, 128, 129,
    131, 132, 134, 135, 136, 137, 138, 141, 142, 143, 144, 145, 146, 147, 148,
    149, 150, 152, 153, 154, 155, 156, 157, 164, 165, 166, 167, 168, 169, 170,
    171, 182, 183, 184, 185, 186, 187, 188, 191, 192, 193, 194, 195, 196, 198,
    199, 200, 205, 206, 208, 210, 212, 213, 215, 218, 220, 221, 222, 223, 224,
    225, 226, 227, 228, 231, 232, 233, 234, 235, 236, 238, 240, 241, 243, 245,
    247, 249, 250, 251, 252, 253, 254, 255, 256, 257, 258, 259, 271, 272, 273,
    290, 292, 300, 303, 304, 305, 310, 319, 320, 327, 328, 329, 330, 331, 362,
    363, 19719996, 55640938, 73398921, 156049354, 171741748, 176606843,
    382093023, 392092235, 483693784, 644342135, 655991488, 687078895,
    825902497, 850595691, 893571522, 895512359, 937362698, 1120581460, 1183024399,
    1233149941, 1307931743, 1403656975, 1542919678, 1773428102, 1818360608,
    1818360609, 1818360610, 1839735485, 1931382933, 1931382934, 1953259897,
    1971053207, 2058629509, 2083052967, 2083778819,
)


def read_database(raw):
    if hashlib.sha256(raw).hexdigest() != SOURCE:
        raise ValueError("use the documented TypeTree database revision")
    # TPK v2, raw LZMA1 stream following the header and five property bytes.
    filters = [dict(id=lzma.FILTER_LZMA1, dict_size=1 << 25, lc=3, lp=0, pb=2)]
    data = lzma.LZMADecompressor(format=lzma.FORMAT_RAW, filters=filters)
    stream = io.BytesIO(data.decompress(raw[25:]))

    def read(fmt="I"):
        record = struct.Struct("<" + fmt)
        values = record.unpack(stream.read(record.size))
        return values[0] if len(values) == 1 else values

    read("Q")
    stream.read(8 * read())
    classes = {}
    for _ in range(read()):
        class_id, count = read("iI")
        versions = classes[class_id] = []
        for _ in range(count):
            version = read("Q")
            root = None
            if read("B"):
                _, _, flags = read("HHB")
                if flags & 64:
                    read("H")
                if flags & 128:
                    root = read("H")
            versions.append((version, root))
    for _ in range(read()):
        read("Q")
        stream.read(4 * read())
    nodes = []
    for _ in range(read()):
        ty, name, size, _, _, flags, count = read("HHihBIH")
        nodes.append((ty, name, size, flags & 0x4000, [read("H") for _ in range(count)]))
    strings = []
    for _ in range(read()):
        length = read("B")
        if length >= 128:
            length = (length & 127) + (read("B") << 7)
        strings.append(stream.read(length).decode())
    assert not stream.read()
    return classes, nodes, strings


FINAL_6000_7 = 6000 << 48 | 7 << 32 | 3 << 8 | 1  # 6000.7.0f1


def measured_fields(cid, version, row):
    """Fields of shipped players that the database lacks.

    PlayerSettings: Win64 players of 6000.0.58f2, 6000.3.5f2, 6000.3.8f1,
    6000.3.20f1, 6000.4.3f1, 6000.6.9f1 and 6000.7.0f1 store one more integer
    after the Vulkan filter lists. The 6000.7.0f1 player also changes the
    managers below; the database ends at 6000.7.0a3. Unnamed fields are not
    read.
    """
    integer = ("int", "crysirror.unnamed", 4, 0)
    size = ("int", "size", 4, 0)
    def array(name, item):
        return ("vector", name, -1, 0, ("Array", "Array", -1, 0, size, item))

    fields = list(row[4:])

    def at(name):
        return next(i for i, f in enumerate(fields) if f[1] == name)

    if cid == 129 and any(f[1] == "androidVulkanAllowFilterList" for f in fields):
        fields.insert(at("androidVulkanAllowFilterList") + 1, integer)
    if version >= FINAL_6000_7:
        if cid == 129:
            i = at("androidSystemBarsBehavior") + 1
            fields[i:i] = [integer] * 8
        elif cid == 141:
            fields.append(array("crysirror.unnamed", ("int", "data", 4, 0)))
        elif cid == 30:
            # Two built-in resources, then the pipeline reference.
            i = at("m_CustomRenderPipeline")
            unnamed = (fields[i][0], "crysirror.unnamed", *fields[i][2:])
            fields[i:i] = [unnamed, unnamed]
            fields.append(integer)
        elif cid == 310:
            i = at("InsightsSettings")
            text = next(f for f in fields if f[0] == "string")
            pair = ("pair", "data", -1, 0, *((text[0], n, *text[2:]) for n in ("first", "second")))
            insights = fields[i]
            fields[i] = (*insights[:6], integer, ("map", "crysirror.packages", *array("", pair)[2:]), *insights[6:])
    return (*row[:4], *fields)


def release_fields(raw):
    classes, nodes, strings = read_database(raw)
    unique = {}

    def expand(i):
        ty, name, size, align, children = nodes[i]
        return (strings[ty], strings[name], size, align, *map(expand, children))

    def index(row):
        row = (*row[:4], *map(index, row[4:]))
        return unique.setdefault(row, len(unique))

    rules = []
    for cid in CLASSES:
        previous = -1
        base = (5 << 48) | (3 << 8) | 4  # 5.0.0f4
        # Collapse changes before our first release into its initial state.
        states = {max(base, v): t for v, t in classes[cid]}
        if cid in (30, 129, 141, 310):
            states.setdefault(FINAL_6000_7, states[max(states)])
        for version, root in sorted(states.items()):
            field = -1 if root is None else index(measured_fields(cid, version, expand(root)))
            if field != previous:
                rules.append((cid, version, field))
                previous = field
    for row in unique:
        yield "\t".join(map(str, row))
    yield "#versions"
    for cid, version, field in sorted(rules):
        stage = "abcfp"[(version >> 8) & 255]
        tag = f"{version >> 48}.{version >> 32 & 65535}.{version >> 16 & 65535}{stage}{version & 255}"
        yield f"{cid}\t{tag}\t{field}"


if __name__ == "__main__":
    print("\n".join(release_fields(Path(sys.argv[1]).read_bytes())))
