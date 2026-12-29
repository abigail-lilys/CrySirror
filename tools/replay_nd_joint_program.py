# SPDX-License-Identifier: MPL-2.0
"""Replay BCAS20097's joint-hierarchy commands (ICE CmdCreatePivotJoints ..
CmdConstraintRot) on a JOINT_HIERARCHY block, one handler at a time.

The user supplies the decrypted EBOOT.elf (the IceAnimation job is taken
from it) and a hierarchy block dumped by
`JH_OUT=DIR cargo run --example joint_programs -- GAME FILTER`. This is an
oracle for the Rust port in crysirror-naughty-dog, not a runtime path; no
original code or game data is kept. The scalar emulator approximates the
SPU reciprocal estimates, so compare values within tolerance.
"""
import argparse
from contextlib import contextmanager
from pathlib import Path
import shutil
import struct
import subprocess

from nd_original_post_fixture import fixture

# Job offsets of the dispatch table entries (LS address - 0x4000).
TABLE = 0xa850
NAMES = {0x26: "InitHierarchyHeader", 0x27: "CreatePivotJoints", 0x28: "Parenting",
         0x29: "SdkDriversRot", 0x2a: "SdkDrivers", 0x2b: "SdkCopyIn",
         0x2c: "SdkDrivenRot", 0x2d: "SdkDriven", 0x2e: "SdkCopyOut", 0x2f: "SdkCopy",
         0x30: "SdkRunBaked", 0x31: "SdkRunSegs", 0x32: "ConstraintPoint",
         0x33: "ConstraintParentPos", 0x34: "ConstraintRot", 0x35: "ConstraintAim",
         0x36: "PatchConstraintData"}


def handler_ranges(job):
    table = [struct.unpack_from(">I", job, TABLE + 4 * i)[0] - 0x4000 for i in range(62)]
    starts = sorted(set(table) | {TABLE})
    handlers = {op: table[op] for op in NAMES}
    ranges = [(s, min(x for x in starts if x > s) - 4) for s in sorted(set(handlers.values()))]
    return handlers, ranges


class Session:
    def __init__(self, child, handlers):
        self.child, self.handlers = child, handlers

    def send(self, line, reply=0):
        self.child.stdin.write((line + "\n").encode())
        self.child.stdin.flush()
        return [self.child.stdout.readline().decode().strip() for _ in range(reply)]

    def load(self, addr, data):
        for k in range(0, len(data), 4096):
            self.send(f"load {addr + k:x} {data[k:k + 4096].hex()}")

    def base(self, *slots):
        self.send("base " + " ".join(f"{s:x}" for s in slots))

    def call(self, op, *args):
        loads, stores = self.send(f"call {self.handlers[op]:x} " + " ".join(f"{a:x}" for a in args), 2)
        parse = lambda s: [int(x, 16) for x in s.split()[1:]]
        return parse(loads), parse(stores)

    def dump(self, addr, length):
        return bytes.fromhex(self.send(f"dump {addr:x} {length:x}", 1)[0])


@contextmanager
def oracle(elf, objdump, cxx):
    data = elf.read_bytes()
    # The job bytes come from the verified ELF inside fixture(); the
    # handler table is read from that same job.
    with fixture(elf, "IceAnimation", [(0, 4)], "nd_spu_hierarchy_fixture.cpp", objdump, cxx) as (_, _, job0):
        handlers, ranges = handler_ranges(job0.read_bytes())
    with fixture(elf, "IceAnimation", ranges, "nd_spu_hierarchy_fixture.cpp", objdump, cxx) as (_, exe, job):
        with subprocess.Popen([str(exe), str(job)], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
            yield Session(child, handlers)
            child.stdin.close()
            if child.wait():
                raise RuntimeError("SPU hierarchy fixture failed")


def programs(jh):
    """(commands, program bytes) per program of a JH 1.10 block."""
    count = struct.unpack_from(">H", jh, 0x16)[0] >> 8
    table = struct.unpack_from(">I", jh, 0x4c)[0]
    out = []
    for i in range(count):
        size, offset = struct.unpack_from(">II", jh, table + 8 * i)
        body = jh[offset:offset + size]
        cmds, pos = [], 0
        while pos + 2 <= size:
            word = struct.unpack_from(">H", body, pos)[0]
            if word == 0:
                break
            argc = word >> 8
            cmds.append((word & 0xff, struct.unpack_from(f">{argc}H", body, pos + 2)))
            pos += 2 * (argc + 1)
        out.append((cmds, body))
    return out


def explore(session, jh):
    progs = programs(jh)
    for i, (cmds, body) in enumerate(progs):
        print(f"program {i}: {len(body)} bytes", [(NAMES.get(op, hex(op)), args) for op, args in cmds])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("elf", type=Path)
    parser.add_argument("hierarchy", type=Path)
    parser.add_argument("--objdump", default=shutil.which("spu-objdump") or "gobjdump")
    parser.add_argument("--cxx", default="/usr/bin/c++")
    args = parser.parse_args()
    with oracle(args.elf, args.objdump, args.cxx) as session:
        explore(session, args.hierarchy.read_bytes())
