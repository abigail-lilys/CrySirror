# SPDX-License-Identifier: MPL-2.0
"""Console image selection and packaging, independent of the platform SDKs."""
import os
from pathlib import Path
import re
import struct
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile

from tools import console_images as images


class ConsoleImages(unittest.TestCase):
    def test_loadable_bytes_exclude_packaged_assets_and_relocations(self):
        with tempfile.TemporaryDirectory() as tmp:
            file = Path(tmp) / "player"
            image = bytearray(4096)
            image[16:20] = b"NRO0"
            struct.pack_into("<I", image, 24, 2048)
            struct.pack_into("<I", image, 56, 64)
            file.write_bytes(image)
            self.assertEqual(images.load_size(file), 2112)
            image[:6] = b"\x7fELF\x01\x01"
            struct.pack_into("<I", image, 28, 52)
            struct.pack_into("<HH", image, 42, 32, 3)
            for i, (kind, size) in enumerate([(1, 300), (1, 120), (5, 900)]):
                struct.pack_into("<I16xI", image, 52 + i * 32, kind, size)
            image[16:20] = b"\x04\xfe\x28\0"
            file.write_bytes(image)
            self.assertEqual(images.load_size(file), 420)
            file.write_bytes(image[:100])
            with self.assertRaises(ValueError):
                images.load_size(file)

    def test_exact_groups(self):
        self.assertEqual(images.profiles(["leaf+kid", "kid"]), ["kid", "kid+leaf"])
        for bad in ([], ["all"], ["launcher"], ["../kid"], ["kid+"],
                    ["leaf+leaf"], ["leaf+kid", "kid+leaf"], ["unknown"]):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                images.profiles(bad)

    def test_factory_gates(self):
        core = (images.ROOT / "crates/crysirror-launch/src/core.rs").read_text()
        registry = core.split("pub fn adapter_registry()", 1)[1].split("Ok(registry)", 1)[0]
        lines = registry.splitlines()
        names = []
        for i, line in enumerate(lines):
            if "::register(&mut registry)" in line:
                match = re.search(r'console_engine = "all", console_engine = "([a-z0-9-]+)"', lines[i - 1])
                self.assertIsNotNone(match, line)
                names.append(match[1])
        self.assertEqual(len(names), len(set(names)))
        self.assertEqual(set(names) - {"unity", "flash"}, images.available())
        self.assertTrue({"leaf", "kid", "luca", "siglus", "bgi", "cmvs"} <= set(names))

    def test_package_contains_only_requested_engines(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            release = root / "target/armv7-sony-vita-newlibeabihf/release"
            release.mkdir(parents=True)
            (root / "build").mkdir()
            (root / "Cargo.toml").touch()
            (root / "Cargo.lock").touch()
            for name in ("crates", "vendor", "platform", "tools", "examples", "docs"):
                (root / name).mkdir()

            def build(args, cwd, check, env=None):
                if env is None:
                    return
                image = env["CRYSIRROR_CONSOLE_IMAGE"]
                self.assertEqual(env["CRYSIRROR_CONSOLE_CATALOG"], "kid,leaf")
                if args[0] == "make":
                    (cwd / args[-1]).write_bytes(image.encode())
                elif image == "launcher":
                    with ZipFile(release / "crysirror_vita_player.vpk", "w") as archive:
                        archive.writestr("eboot.bin", b"launcher")
                        archive.writestr("sce_sys/param.sfo", b"sfo")
                else:
                    (release / "crysirror_vita_player.self").write_bytes(image.encode())

            with patch.multiple(images, VITA=root, SWITCH=root, ROOT=root), \
                    patch.object(images.subprocess, "run", side_effect=build), \
                    patch.object(images, "report"), \
                    patch.dict(os.environ, {"SWITCH_PROGRAM_DIR": "", "SWITCH_CANVAS_DIR": ""}):
                for package, prefix, suffix, launch in [
                    (images.vita, "", "self", "eboot.bin"),
                    (images.switch, "switch/CrySirror/", "nro", "crysirror.nro"),
                ]:
                    path = root / "images.zip"
                    package(path, ["kid", "leaf"], "nightly")
                    with ZipFile(path) as archive:
                        self.assertEqual(archive.read(prefix + launch), b"launcher")
                        for engine in ("kid", "leaf"):
                            self.assertEqual(archive.read(prefix + f"engines/{engine}.{suffix}"),
                                             engine.encode())
                        self.assertEqual(len([p for p in archive.namelist() if "engines/" in p]), 2)
