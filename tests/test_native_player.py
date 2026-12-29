# SPDX-License-Identifier: MPL-2.0
"""Desktop end-to-end checks with authored games.

Set CRYSIRROR_TEST_PLAYER to the release player. Requires Pillow and an
offscreen GPU. All source files and saves live in separate temporary trees.
"""

import json
import os
import struct
import subprocess
import tempfile
import unittest
from pathlib import Path

PLAYER = os.environ.get("CRYSIRROR_TEST_PLAYER")


def words(*nums):
    return struct.pack("<" + "I" * len(nums), *nums)


def siglus(game, *, cancel_prompt=False, editbox=False, keyboard=False):
    # The launcher can receive the Steam executable as its entry path.
    # A non-executable placeholder suffices for a native script session.
    (game / "SiglusEngine_Steam.exe").touch()
    # A single scene calling SYSCOM.END_GAME, then returning. Each
    # language has a different canvas so mixed pairs fail visibly.
    code = (
        b"\x08\x02"
        + words(10, 63)
        + b"\x02"
        + words(10, 242)
        + b"\x30"
        + words(0, 0, 0, 0)
        + b"\x16"
    )
    labels = b""
    strings = b""

    def call(path, args, result=0):
        pushes = b"".join(b"\x02" + words(10, n) for n in (*path, *args))
        types = [10] * len(args)
        return b"\x08" + pushes + b"\x30" + words(0, len(args), *types, 0, result)

    if keyboard:
        # Instant text, OPEN_NOWAIT, TEXT, PP, CLEAR. A hidden message or
        # open history must consume its own key without completing PP.
        code = (
            call((64, 28), (1,)) + call((59,), ())
            + b"\x02" + words(20, 0) + b"\x31" + words(0)
            + b"\x01" + words(43) + call((13,), ()) + call((11,), ())
            + code
        )
        strings = words(0, 3) + "row".encode("utf-16-le")
    elif editbox:
        # Compare EDITBOX[0].GET_TEXT() with a native UTF-16 literal. A
        # missing, repeated or different commit keeps the VM in TIMEWAIT.
        field = (97, 0xFFFFFFFF, 0)
        check = (
            call((*field, 0), (40, 64, 280, 36, 24))
            + call((54,), (3200,))
            + call((*field, 3), (), 20)
            + b"\x02" + words(20, 0) + b"\x22" + words(20, 20)
            + b"\x10\x11" + words(0)
        )
        wait = b"\x01" + words(76) + call((54,), (60000,))
        labels = words(len(check) + len(wait))
        code = check + wait + code
        strings = words(0, 2) + "名字".encode("utf-16-le")
    elif cancel_prompt:
        # SYSTEM.MESSAGEBOX_YESNOCANCEL(7) == 2. Only CANCEL reaches
        # END_GAME within the test window. YES and NO both wait a minute.
        prompt = (
            b"\x08\x02" + words(10, 92) + b"\x02" + words(10, 20)
            + b"\x02" + words(10, 7) + b"\x30" + words(0, 1, 10, 0, 10)
            + b"\x02" + words(10, 2) + b"\x22" + words(10, 10)
            + b"\x10\x11" + words(0)
        )
        wait = (
            b"\x08\x02" + words(10, 54) + b"\x02" + words(10, 60000)
            + b"\x30" + words(0, 1, 10, 0, 0)
        )
        labels = words(len(prompt) + len(wait))
        code = prompt + wait + code
    header = [132] + [132, 0] * 16
    header[2] = len(code)
    header[9:11] = [132 + len(code), 1]
    if labels:
        header[7:9] = [header[9] + 4, 1]
    if strings:
        offset = header[9] + 4 + len(labels)
        header[3:7] = [offset, 1, offset + 8, 1]
    scene = words(*header) + code + words(0) + labels + strings
    index = words(92, *([0] * 12), 92, 1, 100, 1, 110, 1, 118, 1, 0, 0)
    pack = (
        index + words(0, 5) + "entry".encode("utf-16-le") + words(0, len(scene)) + scene
    )
    for lang, size in [("ZH", "640,360"), ("EN", "800,600")]:
        (game / f"Scene{lang}.pck").write_bytes(pack)
        (game / f"Gameexe{lang}.dat").write_text(
            f'#START_SCENE="entry",0\n#SCREEN_SIZE={size}\n#MENU_SCENE=_menu\n',
            encoding="ascii",
        )


def leaf(d):
    # One base function, one extension and a single block calling Wait.
    def function(first, name, kinds):
        return (
            words(first)
            + name.ljust(32, bytes(1))
            + words(len(kinds), 3)
            + bytes(kinds).ljust(16, bytes(1))
            + words(0x80000000) * 16
        )

    scr = b"LSCR" + words(
        20, 1, 0, 20, 0, 0, 5, 3, 30000, 5, 3, 0, 5, 3, 0, 4, 128, 6, 30, 0, 1
    )
    files = [
        ("LFScriptFunc.fnc", function(0, b"SLoad", [5, 3])),
        ("LFScriptFuncEx.fnc", function(128, b"Wait", [3, 3, 3])),
        ("1001.bnr", scr),
    ]
    header = b"KCAP" + words(0, 0, len(files))
    body = b""
    for name, data in files:
        header += (
            words(0)
            + name.encode().ljust(32, b"\0")
            + words(16 + 44 * len(files) + len(body), len(data))
        )
        body += data
    (d / "script.pak").write_bytes(header + body)


def mages(d):
    # Only the string table sizes identify the target SC3 release. Each
    # synthetic chapter has one label and loops on the frame wait.
    counts = {
        0: 118,
        9: 346,
        25: 215,
        41: 269,
        57: 107,
        73: 183,
        89: 351,
        105: 182,
        121: 137,
        137: 113,
        153: 80,
        169: 63,
        185: 258,
    }
    (d / "SCRIPT").mkdir()
    (d / "SCRIPT.cls").write_bytes("".join(f"{n}.scx\r\n" for n in range(193)).encode())
    for name in ("BG", "CHARA", "MASK", "SYSTEM", "BGM", "SE", "VOICE", "MOVIE"):
        (d / (name + ".cls")).write_bytes(b"")
        (d / name).mkdir()
    for n, count in counts.items():
        code = bytes([0, 0x1C, 0, 7, 0, 0])
        base = 16 + len(code)
        text = base + count * 4
        (d / "SCRIPT" / f"{n}.scx").write_bytes(
            b"SC3\0" + words(base, text, 16) + code + words(text) * count + b"\xff"
        )


def lf(d):
    # Block zero displays a message. Supply solid tiles for its frame.
    text = b"CrySirror fixture" + bytes(1)
    code = struct.pack("<HHH", 0, 198, len(text)) + text + struct.pack("<BHH", 2, 1, 1)
    data = b"L\0F\0" + words(1032 + len(code), 1) + bytes(255 * 4) + code
    (d / "sdt.pak").write_bytes(
        b"KCAP"
        + words(1, 0)
        + b"EV_0301MORNING.sdt".ljust(24, bytes(1))
        + words(44, len(data))
        + data
    )
    tile = (
        bytes([0, 0, 2])
        + bytes(9)
        + struct.pack("<HHBB", 64, 64, 32, 40)
        + bytes([90, 65, 33, 255]) * 4096
    )
    hdr = b"KCAP" + words(4)
    for i, num in enumerate([0, 1, 10, 11]):
        hdr += (
            words(0)
            + f"sys{num:04}.tga".encode().ljust(24, bytes(1))
            + words(152 + i * len(tile), len(tile))
        )
    (d / "grp.pak").write_bytes(hdr + tile * 4)


def system4(d):
    (d / "System40.ini").write_text(
        'CodeName="test.ain" GameName="Diagnostic" ViewWidth=640 ViewHeight=480'
    )
    # MAIN reads the clock and returns.
    code = struct.pack("<HIH", 0x63, 13, 0x2F)
    (d / "test.ain").write_bytes(
        b"VERS"
        + words(5)
        + b"CODE"
        + words(len(code))
        + code
        + b"FUNC"
        + words(1, 0)
        + b"main\0"
        + words(0, 10, 0xFFFFFFFF, 0, 0, 0)
        + b"MAIN"
        + words(0)
    )


def system3(game):
    def cmd(op, *args):
        return op.encode() + b"".join(bytes([64 + i, 127]) for i in args)

    script = (
        b"\x02\0"
        + cmd("Y", 8, 32)
        + b"MCGA000.BMP:"
        + cmd("J", 3, 12)
        + cmd("G", 1)
        + b"MCGB000.BMP:"
        + cmd("J", 4, 20)
        + cmd("U", 2, 0)
    )
    script += b"@" + struct.pack("<H", len(script))
    page = (
        b"\2\0\3\0\4\0".ljust(256, b"\0")
        + b"\1\1".ljust(256, b"\0")
        + script.ljust(256, b"\0")
    )
    (game / "Adisk.DAT").write_bytes(page)

    def bmp(depth, w, h, pal, row):
        data = row * h
        return (
            struct.pack(
                "<2sIHHIIiiHHIIiiII",
                b"BM",
                54 + len(pal) + len(data),
                0,
                0,
                54 + len(pal),
                40,
                w,
                h,
                1,
                depth,
                0,
                len(data),
                0,
                0,
                len(pal) // 4,
                0,
            )
            + pal
            + data
        )

    (game / "CGA001.bmp").write_bytes(bmp(24, 48, 32, b"", bytes([32, 64, 255]) * 48))
    (game / "cgb002.BMP").write_bytes(
        bmp(8, 32, 16, bytes([0, 0, 0, 0, 16, 240, 32, 0]), bytes([0] * 16 + [1] * 16))
    )


def system35_command(op, *args):
    return op.encode() + b"".join(
        (bytes([64 + v]) if v <= 0x33 else struct.pack(">H", v)) + b"\x7f"
        for v in args
    )


def system35(game, tag):
    # Set two palette entries, draw a border and flood its interior, then copy an overlapping rectangle.
    cmd = system35_command
    page = tag + struct.pack("<I", 32) + bytes(24)
    page += cmd("PS", 20, 200, 100, 50) + cmd("PS", 21, 10, 240, 48)
    page += (
        cmd("CF", 10, 10, 20, 20, 20)
        + cmd("CB", 10, 10, 20, 20, 21)
        + cmd("CP", 12, 12, 20)
    )
    page += cmd("CC", 10, 10, 20, 20, 14, 14)
    page += b"A@" + struct.pack("<I", len(page))
    (game / "sampleSA.ALD").write_bytes(single_ald(b"entry.sco", page))


def system39_data(game):
    # Overwrite one word, reopen it and use both words as palette indices.
    page = b"S380" + words(32) + bytes(24)
    page += b"!\x81\x54\x7f"  # v1 = 20
    page += b"/\x2a\0data\0\x81\x7f\x41\x7f"
    page += b"LE\0data:\x84\x7f\x42\x7f"
    page += system35_command("PS", 20, 200, 100, 50)
    page += system35_command("PS", 21, 10, 240, 48)
    page += system35_command("CF", 10, 10, 1, 1) + b"\x84\x7f"
    page += system35_command("CF", 12, 12, 1, 1) + b"\x85\x7f"
    page += b"A@" + words(len(page))
    (game / "sampleSA.ALD").write_bytes(single_ald(b"entry.sco", page))
    (game / "DATA").write_bytes(struct.pack("<HHB", 0, 21, 99))
    header = bytes(4) + b"HEL0" + bytes(8)
    (game / "System39.ain").write_bytes(
        b"AIN\0" + bytes((v >> 2) | ((v & 3) << 6) for v in header)
    )


def single_ald(name, data):
    sectors = (32 + len(data) + 255) // 256
    pointers = bytes([1, 0, 0, 2, 0, 0, 2 + sectors, 0, 0]).ljust(256, b"\0")
    links = bytes([1, 1, 0]).ljust(256, b"\0")
    entry = (words(32, len(data)) + bytes(8) + name).ljust(32, b"\0")
    return pointers + links + (entry + data).ljust(256 * sectors, b"\0")


def system35_film(game):
    import io
    from PIL import Image

    # The first numbered opening has no music. Use a real JPEG per slot.
    directory = b"ALK0" + words(3)
    pictures = bytearray()
    for gray in (50, 110, 190):
        frame = io.BytesIO()
        Image.new("RGB", (32, 16), (gray,) * 3).save(frame, "JPEG", quality=95)
        payload = frame.getvalue()
        directory += words(32 + len(pictures), len(payload))
        pictures.extend(payload)
    (game / "opening1.AlK").write_bytes(directory + pictures)
    symbols = words(0) + b"HEL0" + words(0, 1) + b"NightDemonDemo\0"
    symbols += words(1) + b"Run\0" + words(0)
    (game / "System39.ain").write_bytes(
        b"AIN\0" + bytes((v >> 2) | ((v & 3) << 6) for v in symbols)
    )
    page = b"S380" + words(32) + bytes(24)
    page += b"WW\x02\x80\x7f\x01\xe0\x7f\x58\x7f"
    page += b"/\x60" + words(0, 0) + b"\x40\x7f" * 2
    page += b"A@" + words(len(page))
    (game / "sampleSA.ALD").write_bytes(single_ald(b"entry.sco", page))


def system35_audio(game):
    import io
    import wave

    data = io.BytesIO()
    with wave.open(data, "wb") as out:
        out.setparams((1, 1, 8000, 0, "NONE", ""))
        out.writeframes(bytes([128]) * 800)
    (game / "sampleWA.ALD").write_bytes(single_ald(b"effect.wav", data.getvalue()))

    def cmd(op, *args):
        return op + b"".join(bytes([64 + v, 127]) for v in args)

    # Query wavIsPlay after wavWaitEnd. The result chooses the pixel's X.
    page = b"S360" + words(32) + bytes(24)
    page += cmd(b"PS", 20, 45, 30, 10) + cmd(b"/\x0a", 0, 1)
    for row, passes in [(10, 3), (11, 0)]:
        page += cmd(b"/\x0b", 0, passes) + cmd(b"/\x2f", 0)
        page += cmd(b"/\x0e", 0) + b"\x81\x7f"
        page += cmd(b"CF\x81\x7f", row, 1, 1, 20)
        page += cmd(b"/\x0c", 0)
    page += b"A@" + words(len(page))
    (game / "sampleSA.ALD").write_bytes(single_ald(b"entry.sco", page))


@unittest.skipUnless(PLAYER, "set CRYSIRROR_TEST_PLAYER to the release player")
class NativePlayer(unittest.TestCase):
    def play(
        self,
        build,
        engine,
        size,
        enter=(),
        frames=24,
        entry=None,
        language=None,
        keys=(),
        text=(),
        initial_saves=(),
        expected_saves=(),
    ):
        from PIL import Image

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            game = root / "game"
            game.mkdir()
            build(game)
            saves = root / "state" / engine / "local-installed/save"
            for name, data in initial_saves:
                save = saves / name
                save.parent.mkdir(parents=True, exist_ok=True)
                save.write_bytes(data)

            def contents():
                return {
                    p.relative_to(game): p.read_bytes()
                    for p in game.rglob("*")
                    if p.is_file()
                }

            before = contents()

            def run(*args):
                # Offscreen ticks can otherwise finish before the worker opens its first script.
                result = subprocess.run(
                    [
                        PLAYER,
                        "play",
                        game / entry if entry else game,
                        "--data-dir",
                        root / "state",
                        *args,
                    ],
                    env={**os.environ, "CRYSIRROR_OFFSCREEN_PACING_MS": "3"},
                    capture_output=True,
                    check=False,
                    text=True,
                    timeout=60,
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                return json.loads(result.stdout)

            plan = run("--detect-only")
            self.assertEqual(plan["project"]["clients"][0]["adapter"], engine)
            if engine == "siglus":
                config = plan["project"]["clients"][0]["config"]
                self.assertEqual(config["scene"], f"Scene{language}.pck")
                self.assertEqual(config["gameexe"], f"Gameexe{language}.dat")
            track = root / "input.json"
            events = [(i, "enter") for i in enter] + list(keys)
            inputs = [{"frame": i, "pressed": [key]} for i, key in events]
            inputs.extend({"frame": i, "text": value} for i, value in text)
            track.write_text(json.dumps(sorted(inputs, key=lambda event: event["frame"])))
            frame = root / "frame.png"
            result = run(
                "--input-track",
                track,
                "--headless",
                "--frames",
                str(frames),
                "--no-audio",
                "--capture",
                frame,
            )
            self.assertEqual(contents(), before)
            for name, data in expected_saves:
                self.assertEqual((saves / name).read_bytes(), data)
            (session,) = result["runtime"]["sessions"]
            if engine == "siglus":
                # The script writes its configuration on SYSCOM.END_GAME.
                config = saves / "config.sav"
                self.assertEqual(config.is_file(), session["yield"] == "Halted")
            self.assertEqual(session["engine"], engine)
            self.assertIsNone(session["native"].get("error"))
            self.assertEqual(session["native"].get("problems", []), [])
            with Image.open(frame) as shot:
                self.assertEqual(shot.size, size)
                return session, shot.convert("RGB")

    def test_siglus_localized_directory_and_explicit_language(self):
        for entry, language in [
            (None, "ZH"),
            ("SiglusEngine_Steam.exe", "ZH"),
            ("SceneZH.pck", "ZH"),
            ("GameexeZH.dat", "ZH"),
            ("SceneEN.pck", "EN"),
            ("GameexeEN.dat", "EN"),
        ]:
            with self.subTest(entry=entry):
                size = (640, 360) if language == "ZH" else (800, 600)
                session, _ = self.play(
                    siglus, "siglus", size, entry=entry, frames=120, language=language
                )
                self.assertEqual(session["yield"], "Halted")

    def test_siglus_dialog_cancel_returns_the_third_button(self):
        for keys in [
            [(80, "escape")],
            [(80, "mouse_right")],
            [(80, "left"), (100, "space")],
        ]:
            with self.subTest(keys=keys):
                session, _ = self.play(
                    lambda game: siglus(game, cancel_prompt=True),
                    "siglus",
                    (640, 360),
                    frames=180,
                    language="ZH",
                    keys=keys,
                )
                self.assertEqual(session["yield"], "Halted")

    def test_siglus_keyboard_wait_consumes_history_and_visibility_keys(self):
        steps = [(60, "space"), (85, "space"), (110, "page_up"), (140, "page_down"), (160, "z")]
        for decide in [False, True]:
            with self.subTest(decide=decide):
                session, _ = self.play(
                    lambda game: siglus(game, keyboard=True),
                    "siglus",
                    (640, 360),
                    frames=240,
                    language="ZH",
                    keys=steps + ([(190, "x")] if decide else []),
                )
                self.assertEqual(session["yield"] == "Halted", decide)
                if not decide:
                    self.assertIn("line=43 ", session["native"]["native"])

    def test_siglus_chinese_commit_reaches_script_once(self):
        for value, halt in [("字", True), ("前", False)]:
            with self.subTest(value=value):
                session, _ = self.play(
                    lambda game: siglus(game, editbox=True),
                    "siglus",
                    (640, 360),
                    frames=340,
                    language="ZH",
                    text=[(80, "名"), (110, value)],
                )
                if halt:
                    self.assertEqual(session["yield"], "Halted")
                else:
                    self.assertIn("line=76 ", session["native"]["native"])
                    self.assertTrue(session["yield"].startswith("WaitUntil("))

    def test_leaf_lscr_title_to_wait(self):
        session, _ = self.play(leaf, "leaf", (1280, 720), enter=[100], frames=160)
        self.assertEqual(session["native"]["game"]["position"], "1001 at 0x48")

    def test_leaf_lf_title_through_name_entry_to_message(self):
        session, _ = self.play(lf, "leaf", (800, 600), enter=[100, 160], frames=220)
        self.assertEqual(
            session["native"]["game"]["position"], "EV_0301MORNING at 0x1b"
        )

    def test_mages_loose_scripts(self):
        session, _ = self.play(mages, "mages", (1280, 720), frames=100)
        self.assertEqual(session["native"]["profile"], "Memories Off 6 ~T-Wave~")
        self.assertEqual(session["yield"], "WaitForInput")

    def test_system4_main_calls_host_clock_and_returns(self):
        session, _ = self.play(system4, "system4", (640, 480), frames=100)
        self.assertEqual(session["native"]["clock_calls"], 1)
        self.assertEqual(session["yield"], "Halted")

    def check_pixels(self, image, samples):
        for pos, expected in samples:
            actual = image.getpixel(pos)
            for a, b in zip(actual, expected):
                self.assertLessEqual(abs(a - b), 1, (pos, actual, expected))

    def test_system3_external_bitmaps(self):
        _, image = self.play(system3, "system3", (640, 400))
        self.check_pixels(
            image,
            [
                ((28, 17), (255, 64, 32)),
                ((36, 24), (255, 64, 32)),
                ((50, 24), (32, 240, 16)),
                ((90, 24), (0, 0, 0)),
            ],
        )

    def test_system39_numeric_qe_keeps_installed_tail(self):
        session, image = self.play(
            system39_data, "system35", (640, 480),
            expected_saves=[("system35/data", struct.pack("<HHB", 20, 21, 99))],
        )
        self.assertEqual(session["native"]["log"], [])
        self.check_pixels(image, [((10, 10), (200, 100, 50)), ((12, 12), (10, 240, 48))])

    def test_system39_numeric_qe_prefers_an_existing_save(self):
        session, image = self.play(
            system39_data,
            "system35",
            (640, 480),
            initial_saves=[("system35/data", struct.pack("<HHB", 2, 20, 73))],
            expected_saves=[("system35/data", struct.pack("<HHB", 20, 20, 73))],
        )
        self.assertEqual(session["native"]["log"], [])
        self.check_pixels(image, [((12, 12), (200, 100, 50))])

    def test_system39_numeric_qe_preserves_an_unreadable_target(self):
        # A directory at the data path makes open_read fail on every host.
        files = [("system35/data/sentinel", b"unchanged")]
        session, _ = self.play(
            system39_data,
            "system35",
            (640, 480),
            initial_saves=files,
            expected_saves=files,
        )
        log = session["native"]["log"]
        self.assertTrue(any("QE could not read data" in line for line in log), log)
        self.assertTrue(any("saving failed with 255" in line for line in log), log)

    def test_system35_numbered_alk_film(self):
        session, image = self.play(system35_film, "system35", (640, 480), frames=60)
        self.assertEqual(session["native"]["log"], [])
        self.check_pixels(image, [((12, 8), (190, 190, 190)), ((33, 8), (0, 0, 0))])

    def test_system35_waits_for_the_mixer(self):
        session, image = self.play(system35_audio, "system35", (640, 480), frames=120)
        self.assertEqual(session["native"]["log"], [])
        color, black = (45, 30, 10), (0, 0, 0)
        self.check_pixels(
            image,
            [((0, 10), color), ((1, 10), black), ((0, 11), black), ((1, 11), color)],
        )

    def test_system35_indexed_copy(self):
        green, orange = (10, 240, 48), (200, 100, 50)
        for tag in [b"S350", b"S351", b"153S", b"S360", b"S380"]:
            with self.subTest(tag=tag):
                _, image = self.play(
                    lambda game, tag=tag: system35(game, tag), "system35", (640, 480)
                )
                self.check_pixels(
                    image,
                    [
                        ((10, 10), green),
                        ((12, 12), orange),
                        ((14, 14), green),
                        ((15, 15), orange),
                        ((28, 28), orange),
                        ((33, 33), green),
                        ((34, 34), (0, 0, 0)),
                    ],
                )
