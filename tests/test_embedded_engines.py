"""Exercise the integrated desktop adapters through an explicitly supplied player."""
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import unittest


def words(*values):
    return struct.pack(f"<{len(values)}I", *values)


def scene(line):
    code = b"\x01" + words(line) + b"\x16"  # Line number, EOF.
    header = [132] + [132, 0] * 16
    header[2] = len(code)
    header[9:11] = [132 + len(code), 1]
    return words(*header) + code + words(0)


@unittest.skipUnless(os.environ.get("CRYSIRROR_BIN"), "set CRYSIRROR_BIN to a desktop player")
class EmbeddedEngines(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.game = self.root / "game"
        self.game.mkdir()

    def play(self, engine, backend):
        files = {p.relative_to(self.game) for p in self.game.rglob("*")}
        output = subprocess.run(
            [os.environ["CRYSIRROR_BIN"], "play", self.game, "--data-dir", self.root / "state",
             "--no-audio", "--headless", "--frames", "80"],
            env=dict(os.environ, CRYSIRROR_OFFSCREEN_PACING_MS="12"),
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=90,
        )
        self.assertEqual(output.returncode, 0, output.stderr.decode(errors="replace")[-1500:])
        report = json.loads(output.stdout.splitlines()[-1])
        self.assertFalse(report["window_created"])
        session, = report["runtime"]["sessions"]
        self.assertEqual(session["engine"], engine)
        self.assertIn(backend, session["native"]["backend"])
        self.assertEqual(files, {p.relative_to(self.game) for p in self.game.rglob("*")})
        return session["native"]

    def saved(self, name):
        path, = [p for p in (self.root / "state").rglob("*") if p.name.lower() == name]
        data = path.read_bytes()
        self.assertTrue(data)
        return data

    def test_siglus(self):
        (self.game / "Gameexe.dat").write_bytes(
            ('#SCREEN_SIZE=800,600\r\n#START_SCENE="start",0\r\n'
             '#MENU_SCENE="menu",0\r\n').encode("utf-16"))
        names = "startmenu".encode("utf-16-le")
        first, second = scene(1), scene(2)
        index = 108 + len(names)
        (self.game / "Scene.pck").write_bytes(
            words(92, *([0] * 12), 92, 2, 108, 2, index, 2, index + 16, 2, 0, 0)
            + words(0, 5, 5, 4) + names
            + words(0, len(first), len(first), len(second)) + first + second)
        self.assertIn("line=2", self.play("siglus", "siglus_scene_vm/embedded")["native"])
        self.saved("global.sav")
        self.assertIn("line=2", self.play("siglus", "siglus_scene_vm/embedded")["native"])

    def test_bgi(self):
        # Save the global database, yield for several passes, then halt.
        bp = b"\x80\x81" + b"\x80\x5f" * 8 + b"\x17"
        (self.game / "ipl._bp").write_bytes(words(16, len(bp), 0, 0) + bp)
        self.assertIn("Completed", self.play("bgi", "ethornell_vm")["native"])
        saved = self.saved("bgi.gdb")
        # Request a restore on the next boot and reuse the same host save root.
        bp = b"\x80\x80" + bp[2:]
        (self.game / "ipl._bp").write_bytes(words(16, len(bp), 0, 0) + bp)
        self.assertIn("Completed", self.play("bgi", "ethornell_vm")["native"])
        self.assertEqual(self.saved("bgi.gdb"), saved)

    def test_bgi_archive(self):
        bp = b"\x80\x81" + b"\x80\x5f" * 8 + b"\x17"
        bp = words(16, len(bp), 0, 0) + bp
        entry = bytearray(128)
        entry[:7] = b"ipl._bp"
        entry[100:104] = words(len(bp))
        (self.game / "system.arc").write_bytes(b"BURIKO ARC20" + words(1) + entry + bp)
        self.assertIn("Completed", self.play("bgi", "ethornell_vm")["native"])
        self.saved("bgi.gdb")

    def test_softpal(self):
        (self.game / "archive.dat").write_bytes(b"data|")
        (self.game / "Script.src").write_bytes(b"Sv20" + words(0, 12, 0x10015))
        for name in ["File.dat", "Text.dat", "Mem.dat"]:
            (self.game / name).write_bytes(bytes(64))
        (self.game / "Point.dat").write_bytes(b"")
        state = self.play("softpal", "pal_vm")
        self.assertGreater(state["completed_frames"], 0)
        self.assertIn("halted", state["status"])

    def rfvp(self, extended):
        candidates = [os.environ.get("CRYSIRROR_TEST_FONT", ""),
                      "/System/Library/Fonts/Supplemental/Arial.ttf",
                      "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
                      "C:/Windows/Fonts/arial.ttf"]
        font = next((p for p in candidates if Path(p).is_file()), None)
        self.assertIsNotNone(font, "set CRYSIRROR_TEST_FONT to a local TrueType face")
        shutil.copyfile(font, self.game / "default.ttf")
        # InitStack(0,0), Ret, descriptor and an optional cursor syscall.
        code = bytes([8, 0, 0, 0, 1, 0, 0, 4, 4, 0, 0, 0, 2, 0, 1, 0, 0, 0, 2, 65, 0])
        table = b"\x01\x00\x01\x0bCursorShow\x00\x00\x00" if extended else bytes(4)
        (self.game / "example.hcb").write_bytes(code + table)
        state = self.play("rfvp", "native-extensions" if extended else "rfvp/host-session")
        self.assertGreater(state["frames"], 0)

    def test_rfvp(self):
        self.rfvp(False)
        saved = self.saved("rfvp_global.bin")
        self.rfvp(False)
        self.assertEqual(self.saved("rfvp_global.bin"), saved)

    def test_rfvp_cursor_abi(self):
        self.rfvp(True)
