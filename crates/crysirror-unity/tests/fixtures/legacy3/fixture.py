#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Author two historical Windows player scenes using local Unity assemblies."""
import argparse
import io
from pathlib import Path
import shutil
import struct
import subprocess
import wave

UNITY_32 = "3.2.0f4"
UNITY_33 = "3.3.0f4"
UNITY_34 = "3.4.2f3"
UNITY_35 = "3.5.7f6"
UNITY_40 = "4.0.1f2"
UNITY_41 = "4.1.5f1"
UNITY_42 = "4.2.2f1"
UNITY_43 = "4.3.4f1"
UNITY_45 = "4.5.5f1"
UNITY_46 = "4.6.9f1"
UNITY_47 = "4.7.2f1"
WIN64_RELEASES = (UNITY_34, UNITY_35, UNITY_40, UNITY_41, UNITY_42, UNITY_43, UNITY_45, UNITY_46, UNITY_47)

def u32(x): return struct.pack("<I", x)
def i32(x): return struct.pack("<i", x)
def le(xs): return b"".join(map(u32, xs))
def floats(xs): return struct.pack("<" + "f" * len(xs), *xs)
def align(p): return p + bytes((-len(p))%4)
def field(s):
    if isinstance(s, str): s = s.encode()
    return align(u32(len(s)) + s)
def pptr(path, file=0): return le([file, path])
def strings(values): return u32(len(values)) + b"".join(map(field, values))
def encode(rel, rows, externals=(), script_type=None, format8=False):
    win64 = rel in WIN64_RELEASES
    format_9 = win64 and not format8
    body = bytearray()
    order = b"" if format_9 else b"\0"
    meta = bytearray(order + rel.encode() + b"\0" + le([19 if win64 else 5, 0, 0, len(rows)]))
    for key, klass, value in rows:
        offset = len(body) if format_9 else 16 + len(body)
        assert offset % 4 == 0
        type_id = script_type if klass == 114 and script_type is not None else klass
        meta += struct.pack("<iIIiHH", key, offset, len(value), type_id, klass, 0)
        body += align(value)
    meta += u32(len(externals))
    for name in externals:
        meta += b"\0" * 21 + name.encode() + b"\0"
    meta += b"\0" # user info
    if format_9:
        preamble = align(bytes(20) + meta)
        header = struct.pack(">4I", len(meta), len(preamble) + len(body), 9, len(preamble))
        return header + preamble[16:] + body
    return struct.pack(">4I", len(meta), 16+len(body)+len(meta), 8, 0) + body + meta
def script_fields(stage, variant):
    base = i32(172 if stage == 0 else -43)
    base += bytes([int(stage == 0), 0xE1, 0xE2, 0xE3]) + bytes([int(stage != 0), 0, 0, 0])
    base += floats([0.25 if stage == 0 else 2.5])
    if stage == 1:
        return base + i32(42) + field("") + floats([-1.5])
    if variant == "invalid-bool":
        base = base[:4] + b"\x02" + base[5:]
    text = b"\xff" if variant == "invalid-string" else "Unity 測試 😀"
    tail = base + field(text) + i32(101)
    return tail + bytes(4) if variant == "extra-tail" else tail

def scene(stage, release, audio=False, script_variant=None, audio_cursors=False):
    win64 = release in WIN64_RELEASES
    name = "First" if stage == 0 else "Second"
    color = [0.,0.,1.,1.] if stage == 0 else [0.,1.,0.,1.]
    components = [4, 0, 2, 20, 0, 3, 114, 0, 4]
    clips = []
    if audio or audio_cursors:
        components += [81, 0, 6, 82, 0, 7]
        listener = pptr(1) + le([1])
        source = listener + pptr(8) + le([0]) + floats([1., 1.])
        source += le([0, 128]) + floats([1., 1., 500., 0.]) + u32(0)
        source += b"\x00\x01\x00\x00" if release in (UNITY_42, UNITY_43, UNITY_45, UNITY_46, UNITY_47) else u32(0)
        if audio_cursors:
            source += le([0, 2, 2])  # rolloff
            source += u32(1) + floats([0., 0.25, 0., 0.]) + le([2, 2])  # pan level
            source += le([0, 2, 2])  # spread
        else:
            source += le([0, 2, 2]) * 3
        count, rate = (20_000, 48000) if audio_cursors else (128, 44100)
        buffer = io.BytesIO()
        with wave.open(buffer, "wb") as pcm:
            pcm.setparams((1, 2, rate, 0, "NONE", "not compressed"))
            pcm.writeframes(struct.pack("<2h", 8192, -8192) * (count // 2))
        clip = field("Audio probe") + le([2, 20, 0, 0]) + field(buffer.getvalue())
        clips = [(6, 81, listener), (7, 82, source), (8, 83, clip)]
    owner = le([len(components) // 3, *components, 0]) + field(name) + struct.pack("<HB",5,1)
    transform = pptr(1) + floats([0.,0.,0.,1.,0.,0.,-10.,1.,1.,1.]) + u32(0) + pptr(0)
    camera = pptr(1) + b"\1\0\0\0" + u32(2) + floats(color + [0.,0.,1.,1.,.3,1000.,60.]) + bytes(4) + floats([5.,0.]) + struct.pack("<Ii", 0xffffffff,-1) + pptr(0)
    if release in (UNITY_45, UNITY_46, UNITY_47):
        camera += u32(0) + b"\0\1\0\0" + floats([10., .022])
    elif release == UNITY_43:
        camera += b"\0\1"  # m_HDR, m_OcclusionCulling
    elif win64 and release != UNITY_34:
        camera += b"\0"  # m_HDR
    mono = pptr(1) + b"\1\0\0\0" + pptr(5) + field("")
    if script_variant:
        mono += script_fields(stage, script_variant)
    properties = bytes(8) if win64 else b""
    script = field(name) + properties + field(name) + field("HistoricalFixture") + field("FixtureRoot.dll") + b"\0"
    return [(1,1,owner),(2,4,transform),(3,20,camera),(4,114,mono),(5,115,script)] + clips
def stock_cube():
    go = le([3,4,0,22,33,0,23,23,0,24,0]) + field("Stock3D") + struct.pack("<HB",0,1)
    transform = pptr(21) + floats([0.,0.,0.,1.,0.,0.,-5.,1.,1.,1.]) + u32(0) + pptr(0)
    meshfilter = pptr(21) + pptr(10202,1)
    renderer = pptr(21) + b"\1\0\0\xff" + floats([1.,1.,0.,0.]) + u32(1) + pptr(10302,1) + u32(0) + pptr(0)
    return [(21,1,go),(22,4,transform),(23,33,meshfilter),(24,23,renderer)]
def main():
    arg=argparse.ArgumentParser()
    arg.add_argument("release", choices=("3.0.0f5", "3.1.0f4", UNITY_32, UNITY_33, *WIN64_RELEASES))
    arg.add_argument("original_managed", type=Path)
    arg.add_argument("output", type=Path)
    arg.add_argument("--compare-profiles", action="store_true", help="write mismatch control in addition to both scenes")
    arg.add_argument("--format8", action="store_true", help="use the older serialized envelope for 3.4.2f3")
    arg.add_argument("--builtins", type=Path, help="stage an original local Win32 built-in Cube and Diffuse material")
    arg.add_argument("--builtin-mesh", type=Path, help="stage original Win64 default resources for the geometry probe")
    arg.add_argument("--audio", action="store_true", help="include a generated PCM clip in the 3.5 player fixture")
    arg.add_argument("--audio-cursors", action="store_true", help="include a longer cursor test clip on 3.2 and later")
    arg.add_argument("--script-fields", nargs="?", const="valid",
                     choices=["valid", "invalid-bool", "invalid-string", "extra-tail", "wrong-type"],
                     help="include custom MonoBehaviour scalar fields or an invalid control")
    a=arg.parse_args()
    win64 = a.release in WIN64_RELEASES
    if a.format8 and a.release != UNITY_34:
        arg.error("--format8 applies to the 3.4.2f3 Win64 fixture")
    if win64 and (a.builtins or a.compare_profiles):
        arg.error("--builtins and --compare-profiles only apply to the Win32 fixtures")
    if a.builtin_mesh and a.release not in (UNITY_35, UNITY_40, UNITY_41, UNITY_42, UNITY_43, UNITY_45, UNITY_46, UNITY_47):
        arg.error("--builtin-mesh requires a verified Win64 stock Mesh profile")
    if a.audio and a.release != UNITY_35:
        arg.error("--audio requires the 3.5.7f6 profile")
    if a.audio_cursors and not (win64 or a.release in (UNITY_32, UNITY_33)):
        arg.error("--audio-cursors requires a 3.2 or later fixture")
    out=a.output / "Fixture_Data"
    managed=out / "Managed"
    managed.mkdir(parents=True, exist_ok=True)
    libraries = ("mscorlib.dll", "System.dll", "System.Xml.dll", "UnityEngine.dll", "Mono.Security.dll")
    if not win64:
        libraries += ("System.Core.dll", "Boo.Lang.dll", "UnityScript.Lang.dll")
    if win64 or a.release in (UNITY_32, UNITY_33):
        libraries += ("System.Configuration.dll", "System.Security.dll")
    for name in libraries:
        source=(a.original_managed/name).resolve(strict=True)
        target=managed/name
        # Launcher reads must stay within the authored install directory.
        with target.open("xb") as output:
            output.write(source.read_bytes())
    defines = ["-define:FORMAT_9"] if win64 and a.release != UNITY_34 else []
    if a.release in (UNITY_40, UNITY_41, UNITY_42, UNITY_43, UNITY_45, UNITY_46, UNITY_47):
        defines.append("-define:UNITY_4")
    if a.release in (UNITY_43, UNITY_45, UNITY_46, UNITY_47):
        defines.extend(["-define:UNITY_ROUNDED_EDGES", "-define:UNITY_PHYSICS_2D"])
    if a.release in (UNITY_45, UNITY_46, UNITY_47):
        defines.extend(["-define:UNITY_OBLIQUE_CAMERA", "-define:UNITY_COMPONENTS_IN_PARENT"])
    if a.script_fields:
        defines.append("-define:SCRIPT_FIELDS")
    if a.builtin_mesh:
        defines.append("-define:STOCK_MESH")
        if a.release == UNITY_40:
            defines.append("-define:STOCK_MESH_40")
        if a.release in (UNITY_41, UNITY_42):
            defines.append("-define:STOCK_MESH_41_42")
    subprocess.run(
        ["mcs","-nologo","-nostdlib","-sdk:2","-target:library", *defines,
         f"-r:{managed/'mscorlib.dll'}",f"-r:{managed/'UnityEngine.dll'}",f"-out:{managed/'FixtureRoot.dll'}",
         str(Path(__file__).with_name("FixtureRoot.cs")), str(Path(__file__).with_name("TagProbe.cs"))],
        check=True)
    flags = {UNITY_35: 10, UNITY_40: 12, UNITY_41: 12, UNITY_42: 14, UNITY_43: 14, UNITY_45: 14, UNITY_46: 15, UNITY_47: 15}.get(a.release, 8)
    build = align(strings(["Assets/First.unity","Assets/Second.unity"]) + bytes(flags))
    build += field(a.release) + field("")
    manager=u32(1) + pptr(5) + strings(["FixtureRoot.dll"])
    settings=field("") + bytes(20) + field("Historical Test") + field("Format 8 測試") + le([320,240])
    resource = u32(1) + field("catalog/sentinel") + pptr(14)
    if a.release in (UNITY_32, UNITY_33, UNITY_34):
        settings = bytes(20) + field("Historical Test") + field("Format 8 測試") + field("") + le([320,240])
    elif win64:
        build += u32(0)  # BuildSettings map
        if a.release in (UNITY_46, UNITY_47):
            settings = bytes(28) + field("Historical Test") + field("Format 9 測試") + bytes(16) + le([320,240])
        elif a.release in (UNITY_40, UNITY_41, UNITY_42, UNITY_43, UNITY_45):
            settings = bytes(24) + field("Historical Test") + field("Format 9 測試") + bytes(16) + le([320,240])
        else:
            settings = bytes(24) + field("Historical Test") + field("Format 9 測試") + field("") + le([320,240])
        resource += u32(0)  # ResourceManager.m_DependentAssets
    text = field("Sentinel") + field("Unity 3.0 — scene resource") + field("Assets/Resources/Catalog/Sentinel.txt")
    scenes = scene(0, a.release, a.audio, a.script_fields, a.audio_cursors)
    authored=scenes+[(10,141,build),(11,116,manager),(12,129,settings),(13,147,resource),(14,49,text)]
    stock_resources = a.builtins or a.builtin_mesh
    if stock_resources:
        stock=out/"Resources"
        stock.mkdir(exist_ok=True)
        shutil.copyfile(stock_resources, stock/"unity default resources")
    if a.builtins:
        authored += stock_cube()
    script_type = -1 if a.script_fields and a.script_fields != "wrong-type" else None
    (out/"mainData").write_bytes(encode(a.release, authored, ["library/unity default resources"] if a.builtins else [], script_type, a.format8))
    (out/"level0").write_bytes(encode(a.release, scene(1, a.release, script_variant=a.script_fields), script_type=script_type, format8=a.format8))
    if a.compare_profiles:
        other="3.1.0f4" if a.release=="3.0.0f5" else "3.0.0f5"
        (out/"wrongLevel").write_bytes(encode(other, scene(1, other)))
if __name__=="__main__": main()
