"""Write a synthetic LiveMaker installation (no proprietary data).

game.exe = 'MZ' stub + VF archive (LiveMaker 3 obfuscation) + base + 'lv'.
Archive: live.lpb, 00000001.lsb (entry chart), sub.lsb, bg.gal (Gale105).
With `--wipes`, the entry chart instead runs Flip with every wipe id 0..38
(600 ms each, recolouring the background between flips; Shadow uses bg.gal
as its mask) and then terminates. With `--cinema`, an image shows a
LiveMotion (cin.lmt, 320×240) whose front and back box tracks change screens
through a Crack wipe track and then a BlurWhite wipe track.
"""
import struct, sys, zlib, os

def s(t):
    b = t.encode("cp932")
    return struct.pack("<I", len(b)) + b

def p_int(v): return b"\x01" + struct.pack("<i", v)
def p_str(v): return b"\x04" + s(v)
def p_var(v): return b"\x00" + s(v)
def p_flag(v): return b"\x03" + bytes([v])

def expr(entries):
    out = struct.pack("<I", len(entries))
    for op, name, operands in entries:
        out += bytes([op]) + s(name) + struct.pack("<I", len(operands)) + b"".join(operands)
    return out

def to(v): return expr([(1, "____arg", [v])])
EMPTY = struct.pack("<I", 0)

PR = dict(NAME=1, PARENT=2, SOURCE=3, LEFT=4, TOP=5, WIDTH=6, HEIGHT=7, COLOR=9,
          ALPHA=0x0C, PRIORITY=0x0D, MARGINX=0x34, MARGINY=0x35, FONTHEIGHT=0x11,
          FONTCOLOR=0x14, TEXTDELAY=0x53, AMP=0x6C, WAVELEN=0x6D, ZOOMX=0x08, POWER=0x5A, ORIGWIDTH=0x5B, ORIGHEIGHT=0x5C, DELAY=0x1B, APPEARX=0x5D,
          APPEARY=0x5E, PARTMOTION=0x5F, PARAM=0x60, PARAM2=0x61, PARAM3=0x67)
KIND = dict(Label=3, Jump=4, Call=5, Exit=6, Wait=7, BoxNew=8, ImgNew=9, MesNew=10,
            Calc=0x0E, VarNew=0x0F, SetProp=0x12, TextIns=0x14, Terminate=0x2D, Flip=0x0D, WaveNew=0x31, FireNew=0x25, ParticleNew=0x24)

def header(props):
    out = struct.pack("<I", 117) + b"\x00" + struct.pack("<II", 0x40, 32)
    for k in range(0x40):
        bits = bytearray(32)
        for p in props.get(k, []):
            i = p - 1
            bits[i // 8] |= 1 << (i % 8)
        out += bytes(bits)
    return out

class Chart:
    def __init__(self, props):
        self.props = props
        self.cmds = []
    def cmd(self, kind, body, indent=0):
        self.cmds.append(bytes([KIND[kind]]) + struct.pack("<I", indent) + b"\x00\x00" +
                         struct.pack("<I", len(self.cmds)) + body)
    def bytes(self):
        return header(self.props) + struct.pack("<I", len(self.cmds)) + b"".join(self.cmds)

def tpword(text):
    out = b"TpWord105" + struct.pack("<I", 1)
    out += struct.pack("<Iiii", len(text), -1, -1, 0) + b"\x00\x00" + struct.pack("<I", 0) + s("") + s("") + struct.pack("<II", 0, 0)
    out += struct.pack("<I", 0) + struct.pack("<I", 0)
    body = b""
    n = 0
    for ch in text:
        if ch == "\n":
            body += b"\x03" + struct.pack("<i", -1) + b"\x00"
        else:
            enc = ch.encode("cp932")
            code = enc[0] if len(enc) == 1 else (enc[0] << 8 | enc[1])
            body += b"\x01" + struct.pack("<iiI", -1, -1, 0) + struct.pack("<H", code) + struct.pack("<i", 0)
        n += 1
    body += b"\x03" + struct.pack("<i", -1) + b"\x01"  # <PG>
    n += 1
    return out + struct.pack("<I", n) + body

def gal(w, h):
    hdr = bytearray(0x28)
    struct.pack_into("<iiiii", hdr, 0, 105, w, h, 24, 1)
    hdr[0x16] = 1  # raw blocks, no block size → raw rows
    out = b"Gale105" + struct.pack("<I", len(hdr)) + bytes(hdr)
    out += struct.pack("<I", 0) + struct.pack("<I", 0) + bytes(9) + struct.pack("<iiii", 1, w, h, 24)
    out += struct.pack("<ii", 0, 0) + b"\x01" + struct.pack("<ii", -1, 255) + b"\x01" + struct.pack("<I", 0)
    stride = (w * 3 + 3) & ~3
    pix = bytearray(stride * h)
    for y in range(h):
        for x in range(w):
            o = y * stride + x * 3
            pix[o:o + 3] = bytes([40 + x * 2 % 200, 60 + y * 2 % 180, 180])  # BGR
    out += struct.pack("<i", len(pix)) + bytes(pix)
    astride = (w + 3) & ~3
    alpha = bytes([255]) * (astride * h)
    out += struct.pack("<i", len(alpha)) + alpha
    return out

def lpb(init):
    out = struct.pack("<I", 117) + s("Synthetic LiveMaker") + struct.pack("<QQ", 0, 0)
    out += s(init) + s("") + s("") + struct.pack("<I", 0) + b"\x00" + b"\x00" + s(".wav.ogg")
    out += b"\x00\x00\x01" + s("") + s("") + struct.pack("<I", 0)
    return out

def tprng(seed):
    cur = 0
    while True:
        cur = (cur * 5 + seed) & 0xFFFFFFFF
        yield cur

def archive(files):
    out = b"vf" + struct.pack("<II", 102, len(files))
    key = tprng(0x75D6EE39)
    for name, _, _ in files:
        b = name.encode("cp932")
        out += struct.pack("<I", len(b)) + bytes(c ^ (next(key) & 0xFF) for c in b)
    head = len(out) + (len(files) + 1) * 8 + len(files) * 10
    stored = [zlib.compress(d) if z else d for _, d, z in files]
    offs = [head]
    for d in stored:
        offs.append(offs[-1] + len(d))
    key = tprng(0x75D6EE39)
    for o in offs:
        k = next(key)
        hi = 0xFFFFFFFF if k & 0x80000000 else 0
        out += struct.pack("<II", (o ^ k) & 0xFFFFFFFF, hi)
    out += bytes(0 if z else 1 for _, _, z in files)
    out += bytes(4 * len(files)) + bytes(4 * len(files)) + bytes(len(files))
    assert len(out) == head
    return out + b"".join(stored)

def main(dest):
    props = {KIND["BoxNew"]: [PR[k] for k in ("NAME", "LEFT", "TOP", "WIDTH", "HEIGHT", "COLOR")],
             KIND["ImgNew"]: [PR[k] for k in ("NAME", "SOURCE", "LEFT", "TOP", "PRIORITY")],
             KIND["MesNew"]: [PR[k] for k in ("NAME", "LEFT", "TOP", "WIDTH", "HEIGHT", "PRIORITY", "MARGINX", "MARGINY", "FONTHEIGHT", "FONTCOLOR", "TEXTDELAY")]}
    c = Chart(props)
    c.cmd("VarNew", s("count") + b"\x01" + to(p_int(0)) + b"\x00")
    c.cmd("BoxNew", to(p_str("back")) + to(p_int(0)) + to(p_int(0)) + to(p_int(800)) + to(p_int(600)) + to(p_int(0x402010)))
    c.cmd("ImgNew", to(p_str("pic")) + to(p_str("graphics\\bg")) + to(p_int(80)) + to(p_int(60)) + to(p_int(5)))
    mes = {"NAME": p_str("msg"), "LEFT": p_int(40), "TOP": p_int(420), "WIDTH": p_int(720), "HEIGHT": p_int(150),
           "PRIORITY": p_int(10), "MARGINX": p_int(16), "MARGINY": p_int(12), "FONTHEIGHT": p_int(24),
           "FONTCOLOR": p_int(0xFFFFFF), "TEXTDELAY": p_int(20)}
    # Component values follow ascending property id (flag-bit order).
    c.cmd("MesNew", b"".join(to(v) for k, v in sorted(mes.items(), key=lambda kv: PR[kv[0]])))
    c.cmd("Label", s("loop"))
    # Call sub.lsb, which increments the counter and moves the picture.
    c.cmd("Call", s("sub.lsb") + struct.pack("<I", 0) + s("") + EMPTY + struct.pack("<I", 0))
    text = tpword("LiveMaker synthetic chart: page one\nこんにちは、世界。")
    c.cmd("TextIns", struct.pack("<I", len(text)) + text + to(p_str("msg")) + to(p_flag(1)) + to(p_flag(1)) + EMPTY)
    c.cmd("Wait", EMPTY + to(p_int(300)) + EMPTY)
    # Jump back to `loop` (command 4) while count < 3.
    c.cmd("Jump", s("00000001.lsb") + struct.pack("<I", 4) + expr([(0x0E, "____arg", [p_var("count"), p_int(3)])]))
    c.cmd("Terminate", b"")
    sub = Chart({})
    sub.cmd("Calc", expr([(2, "count", [p_var("count"), p_int(1)])]))
    sub.cmd("SetProp", to(p_str("pic")) + to(p_int(PR["LEFT"] - 1)) + expr([(4, "____arg", [p_var("count"), p_int(100)])]))
    sub.cmd("Exit", EMPTY)
    files = [("live.lpb", lpb("00000001.lsb"), True), ("00000001.lsb", c.bytes(), True),
             ("sub.lsb", sub.bytes(), False), ("graphics\\bg.gal", gal(320, 240), True)]
    arc = archive(files)
    exe = b"MZ" + bytes(126)
    data = exe + arc + struct.pack("<I", len(exe)) + b"lv"
    os.makedirs(dest, exist_ok=True)
    open(os.path.join(dest, "game.exe"), "wb").write(data)

def flip(c, wipe, ms, p1, p2, source=""):
    # wipe, time, reverse, act, targets, delete, param1, param2, source, stop, difference
    c.cmd("Flip", to(p_int(wipe)) + to(p_int(ms)) + to(p_flag(0)) + to(p_int(0)) + struct.pack("<I", 0)
          + to(p_flag(0)) + to(p_int(p1)) + to(p_int(p2)) + to(p_str(source)) + to(p_flag(0)) + EMPTY)

def main_wipes(dest):
    props = {KIND["BoxNew"]: [PR[k] for k in ("NAME", "LEFT", "TOP", "WIDTH", "HEIGHT", "COLOR")],
             KIND["ImgNew"]: [PR[k] for k in ("NAME", "SOURCE", "LEFT", "TOP", "PRIORITY")],
             KIND["WaveNew"]: [PR[k] for k in ("NAME", "LEFT", "TOP", "WIDTH", "HEIGHT", "PRIORITY", "AMP", "WAVELEN")],
             KIND["FireNew"]: [PR[k] for k in ("NAME", "LEFT", "TOP", "ZOOMX", "PRIORITY", "POWER", "ORIGWIDTH", "ORIGHEIGHT")],
             KIND["ParticleNew"]: [PR[k] for k in ("NAME", "SOURCE", "LEFT", "TOP", "WIDTH", "HEIGHT", "PRIORITY", "DELAY",
                                                   "APPEARX", "APPEARY", "PARTMOTION", "PARAM", "PARAM2", "PARAM3")]}
    c = Chart(props)
    c.cmd("BoxNew", to(p_str("back")) + to(p_int(0)) + to(p_int(0)) + to(p_int(800)) + to(p_int(600)) + to(p_int(0x402010)))
    c.cmd("ImgNew", to(p_str("pic")) + to(p_str("graphics\\bg")) + to(p_int(80)) + to(p_int(60)) + to(p_int(5)))
    c.cmd("Wait", EMPTY + to(p_int(100)) + EMPTY)
    colors = [0x2040C0, 0xC04020, 0x20A040, 0xA0A020]
    for wipe in range(39):
        c.cmd("SetProp", to(p_str("back")) + to(p_int(PR["COLOR"] - 1)) + to(p_int(colors[wipe % 4])))
        c.cmd("SetProp", to(p_str("pic")) + to(p_int(PR["LEFT"] - 1)) + to(p_int(80 + 200 * (wipe % 2))))
        pie = wipe in (31, 34, 35)
        flip(c, wipe, 600, 0 if pie else 24, 0 if pie else 12, "graphics\\bg" if wipe == 19 else "")
    # A wave over the picture (WaveNew distorts what is drawn beneath it).
    c.cmd("WaveNew", to(p_str("wave")) + to(p_int(60)) + to(p_int(40)) + to(p_int(400)) + to(p_int(300))
          + to(p_int(20)) + to(p_int(16)) + to(p_int(60)))
    # A fire at 2× zoom (FireNew simulates a heat buffer every 40 ms).
    c.cmd("FireNew", to(p_str("fire")) + to(p_int(500)) + to(p_int(300)) + to(p_int(512)) + to(p_int(30))
          + to(p_int(100)) + to(p_int(80)) + to(p_int(100)))
    # Falling particles (motion 1) appearing at a random x along the top.
    c.cmd("ParticleNew", to(p_str("snow")) + to(p_str("graphics\\dot")) + to(p_int(0)) + to(p_int(0)) + to(p_int(800))
          + to(p_int(600)) + to(p_int(40)) + to(p_str("40")) + to(p_str("Random(800)")) + to(p_str("0"))
          + to(p_int(1)) + to(p_int(3)) + to(p_int(10)) + to(p_int(40)))
    c.cmd("Wait", EMPTY + to(p_int(1500)) + EMPTY)
    c.cmd("Terminate", b"")
    files = [("live.lpb", lpb("00000001.lsb"), True), ("00000001.lsb", c.bytes(), True),
             ("graphics\\bg.gal", gal(320, 240), True), ("graphics\\dot.gal", gal(12, 12), True)]
    arc = archive(files)
    exe = b"MZ" + bytes(126)
    os.makedirs(dest, exist_ok=True)
    open(os.path.join(dest, "game.exe"), "wb").write(exe + arc + struct.pack("<I", len(exe)) + b"lv")

def lmt():
    i = lambda v: struct.pack("<i", v)
    st = lambda t: i(len(t)) + t
    def base(ty, start, dur, back, order):
        return bytes([ty]) + i(-1) + i(dur) + i(0) + i(start) + i(0) + i(order) + bytes([0, 0, back]) + st(b"")
    def box(back, order, x, y, w, h, color):
        return (base(2, 0, 400, back, order) + i(x) + i(y) + i(x) + i(y) + bytes([0, 0]) + i(0) + i(0)
                + i(w) + i(h) + i(w) + i(h) + i(color) + i(color) + i(0) + i(0) + i(0) + i(0)
                + bytes(32) + bytes([0, 0]) + bytes(16))
    def wipe(kind, start, dur, p1, p2):
        return base(3, start, dur, 0, 10) + bytes([kind]) + st(b"") + i(p1) + i(p2) + bytes([0]) + bytes([0])
    tracks = [box(0, 1, 0, 0, 320, 240, 0x2020C0), box(0, 2, 40, 40, 120, 80, 0xC0C0C0),
              box(1, 1, 0, 0, 320, 240, 0x20A020), box(1, 2, 180, 120, 100, 80, 0x20C0C0),
              wipe(29, 20, 90, 16, 1), wipe(25, 140, 60, 0, 0)]
    return b"LiveMotion113" + i(320) + i(240) + i(0) + bytes([0]) + bytes(8) + i(0) + i(len(tracks)) + b"".join(tracks)

def main_cinema(dest):
    props = {KIND["BoxNew"]: [PR[k] for k in ("NAME", "LEFT", "TOP", "WIDTH", "HEIGHT", "COLOR")],
             KIND["ImgNew"]: [PR[k] for k in ("NAME", "SOURCE", "LEFT", "TOP", "PRIORITY")]}
    c = Chart(props)
    c.cmd("BoxNew", to(p_str("back")) + to(p_int(0)) + to(p_int(0)) + to(p_int(800)) + to(p_int(600)) + to(p_int(0x402010)))
    c.cmd("ImgNew", to(p_str("cin")) + to(p_str("graphics\\cin.lmt")) + to(p_int(40)) + to(p_int(40)) + to(p_int(5)))
    c.cmd("Wait", EMPTY + to(p_int(5000)) + EMPTY)
    c.cmd("Terminate", b"")
    files = [("live.lpb", lpb("00000001.lsb"), True), ("00000001.lsb", c.bytes(), True),
             ("graphics\\cin.lmt", lmt(), True)]
    arc = archive(files)
    exe = b"MZ" + bytes(126)
    os.makedirs(dest, exist_ok=True)
    open(os.path.join(dest, "game.exe"), "wb").write(exe + arc + struct.pack("<I", len(exe)) + b"lv")

if "--cinema" in sys.argv[2:]:
    main_cinema(sys.argv[1])
elif "--wipes" in sys.argv[2:]:
    main_wipes(sys.argv[1])
else:
    main(sys.argv[1])
