# SPDX-License-Identifier: MPL-2.0
"""Build an authored format 5/6 standalone scene with an original local framework."""
import argparse
from pathlib import Path
import shutil
import struct
import subprocess


def scene(version, order, second=False):
    def pack(fmt, *values):
        return struct.pack(order + fmt, *values)

    def num(value):
        return pack("i", value)

    def string(text):
        b = text.encode()
        return num(len(b)) + b

    def pointer(index):
        return pack("ii", 0, index)

    def node(ty, name, size=-1, *children):
        return (
            ty.encode()
            + b"\0"
            + name.encode()
            + b"\0"
            + pack("iiiiii", size, 0, int(ty == "Array"), 1, 0, len(children))
            + b"".join(children)
        )

    def vector(name, data):
        return node("vector", name, -1, node("Array", "Array", -1, node("int", "size", 4), data))

    types = {
        129: node(
            "PlayerSettings",
            "Base",
            -1,
            node("string", "companyName"),
            node("string", "productName"),
            node("int", "defaultScreenWidth", 4),
            node("int", "defaultScreenHeight", 4),
        ),
        141: node("BuildSettings", "Base", -1, vector("levels", node("string", "data"))),
        116: node(
            "MonoManager",
            "Base",
            -1,
            vector("m_AssemblyNames", node("string", "data")),
            vector("m_AssemblyIdentifiers", node("string", "data")),
        ),
        5: node(
            "TimeManager", "Base", 8, node("float", "Fixed Timestep", 4), node("float", "m_TimeScale", 4)
        ),
        1: node(
            "GameObject",
            "Base",
            -1,
            vector(
                "m_Component",
                node("pair", "data", 12, node("int", "first", 4), node("PPtr<Component>", "second", 8)),
            ),
            node("bool", "m_IsActive", 1),
            node("string", "m_Name"),
        ),
        4: node(
            "Transform",
            "Base",
            16,
            node("PPtr<GameObject>", "m_GameObject", 8),
            node("PPtr<Transform>", "m_Father", 8),
        ),
        20: node(
            "Camera",
            "Base",
            29,
            node("PPtr<GameObject>", "m_GameObject", 8),
            node("bool", "m_Enabled", 1),
            node("int", "m_ClearFlags", 4),
            node("ColorRGBA", "m_BackGroundColor", 16, *(node("float", c, 4) for c in "rgba")),
        ),
        115: node(
            "MonoScript",
            "Base",
            -1,
            node("string", "m_Name"),
            node("string", "m_PathName"),
            node("string", "m_ClassName"),
            node("string", "m_AssemblyIdentifier"),
            node("bool", "m_IsEditorScript", 1),
        ),
        -1: node(
            "MonoBehaviour",
            "Base",
            -1,
            node("PPtr<GameObject>", "m_GameObject", 8),
            node("bool", "m_Enabled", 1),
            node("PPtr<MonoScript>", "m_Script", 8),
        ),
    }
    objects = [
        (129, string("CrySirror") + string("Early") + num(512) + num(384)),
        (141, num(2) + string("Assets/First.unity") + string("Assets/Second.unity")),
        (116, num(1) + string("Assembly - CSharp.dll") + num(1) + string("CSharp")),
        (5, pack("ff", 0.02, 1.0)),
        (
            1,
            num(3)
            + num(4)
            + pointer(6)
            + num(114)
            + pointer(8)
            + num(20)
            + pointer(9)
            + b"\1"
            + string("Other" if second else "Owner"),
        ),
        (4, pointer(5) + pointer(0)),
        (115, string("FirstScript") + string("") + string("FirstScript") + string("CSharp") + b"\0"),
        (-1, pointer(5) + b"\1" + pointer(7)),
        (20, pointer(5) + b"\1" + num(2) + pack("ffff", 0.0, float(second), float(not second), 1.0)),
    ]
    body = bytearray()
    meta = bytearray([int(order == ">")]) + num(len(types))
    for kind, tree in types.items():
        meta += num(kind) + tree
    meta += num(len(objects))
    for index, (kind, payload) in enumerate(objects, 1):
        meta += pack("iIIiHH", index, 16 + len(body), len(payload), kind, 114 if kind < 0 else kind, 0)
        body += payload
    meta += num(0) + b"\0"
    return struct.pack(">IIII", len(meta), 16 + len(body) + len(meta), version, 0) + body + meta


def build(dll, out, version, mac):
    data = out / ("Contents/Data" if mac else "Early_Data")
    framework = out / "Contents/Resources" if mac else data / "Managed"
    scripts = data if mac else framework
    for d in (data, framework):
        d.mkdir(exist_ok=True, parents=True)
    shutil.copyfile(dll, framework / "UnityEngine.dll")
    subprocess.run(
        [
            "mcs",
            "-sdk:2",
            "-target:library",
            "-r:" + str(framework / "UnityEngine.dll"),
            "-out:" + str(scripts / "EarlyCallbacks.dll"),
            str(Path(__file__).with_name("FirstScript.cs")),
        ],
        check=True,
    )
    (scripts / "EarlyCallbacks.dll").replace(scripts / "Assembly - CSharp.dll")
    order = ">" if mac else "<"
    (data / "mainData").write_bytes(scene(version, order))
    (data / "level0").write_bytes(scene(version, order, True))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("framework", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--format", type=int, choices=(5, 6), required=True)
    parser.add_argument("--mac", action="store_true")
    args = parser.parse_args()
    build(args.framework, args.out, args.format, args.mac)
