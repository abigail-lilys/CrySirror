#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Package a console launcher and independently linked engine images."""

import argparse
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tempfile
from zipfile import ZipFile, ZIP_DEFLATED

ROOT = Path(__file__).resolve().parents[1]
VITA = ROOT / "platform/psv/player"
SWITCH = ROOT / "platform/switch/runtime"
TOOLCHAIN = "nightly-2026-09-17"


def available():
    # Keep the packager's allowlist tied to the actual factory gates.
    source = (ROOT / "crates/crysirror-launch/src/core.rs").read_text().split("Ok(registry)", 1)[0]
    return set(re.findall(r'console_engine = "([a-z0-9-]+)"', source)) - {"all", "flash", "unity"}


def profiles(requested):
    allowed = available()
    result = []
    for entry in requested:
        names = entry.split("+")
        if not set(names) <= allowed or len(set(names)) != len(names):
            raise ValueError(f"unknown or repeated engine in {entry!r}")
        name = "+".join(sorted(names))
        if name in result or len(name) > 120:
            raise ValueError(f"duplicate or oversized image name {name!r}")
        result.append(name)
    if not result:
        raise ValueError("select at least one engine")
    return sorted(result)


def environment(image, catalog):
    return {**os.environ, "CRYSIRROR_CONSOLE_IMAGE": image,
            "CRYSIRROR_CONSOLE_CATALOG": ",".join(catalog)}


def load_size(path):
    """Uncompressed segment bytes including zero-fill, before loader alignment."""
    with path.open("rb") as f:
        header = f.read(64)
        if len(header) == 64 and header[16:20] == b"NRO0":
            size, = struct.unpack_from("<I", header, 24)
            bss, = struct.unpack_from("<I", header, 56)
            if 64 <= size <= path.stat().st_size:
                return size + bss
        if header.startswith(b"\x7fELF\x01\x01") and len(header) == 64:
            offset, = struct.unpack_from("<I", header, 28)
            stride, count = struct.unpack_from("<HH", header, 42)
            if stride >= 32 and offset + count * stride <= path.stat().st_size:
                total = 0
                for i in range(count):
                    f.seek(offset + i * stride)
                    kind, size = struct.unpack("<I16xI", f.read(24))
                    if kind == 1:  # PT_LOAD.p_memsz already includes .bss
                        total += size
                if total:
                    return total
    raise ValueError(f"invalid console image {path}")


def report(image, path):
    print(f"{image}: {load_size(path) / 2**20:.2f} MiB of loadable segments", flush=True)


def vita(output, engines, toolchain):
    subprocess.run(["python3", "../../console-sqlite/prepare.py", "target/console-sqlite"],
                   cwd=VITA, check=True)
    release = VITA / "target/armv7-sony-vita-newlibeabihf/release"
    with ZipFile(output, "w", ZIP_DEFLATED, compresslevel=1) as package:
        for image in [*engines, "launcher"]:
            step = "vpk" if image == "launcher" else "eboot"
            subprocess.run(["cargo", "+" + toolchain, "vita", "build", step, "--",
                            "--release", "--locked"], cwd=VITA, check=True,
                           env=environment(image, engines))
            report(image, release / "crysirror_vita_player.velf")
            if image != "launcher":
                package.write(release / "crysirror_vita_player.self", f"engines/{image}.self")
        with ZipFile(release / "crysirror_vita_player.vpk") as launcher:
            for member in launcher.infolist():
                if member.filename.startswith("engines/"):
                    raise ValueError("unexpected engine in launcher assets")
                with launcher.open(member) as src, package.open(member.filename, "w") as dst:
                    shutil.copyfileobj(src, dst, 1024 * 1024)


def switch(output, engines, toolchain):
    if os.getenv("SWITCH_PROGRAM_DIR") or os.getenv("SWITCH_CANVAS_DIR"):
        raise ValueError("personal shader packages cannot be included in engine packs")
    # Keep the target-specific libc and SQLite patches out of the desktop lock.
    workspace = ROOT / "target/console-images/workspace"
    workspace.mkdir(parents=True, exist_ok=True)
    for file in ("Cargo.toml", "Cargo.lock"):
        shutil.copyfile(ROOT / file, workspace / file)
    for name in ("crates", "vendor", "platform", "tools", "examples", "docs"):
        link = workspace / name
        if not link.exists():
            link.symlink_to(ROOT / name, target_is_directory=True)
    with ZipFile(output, "w", ZIP_DEFLATED, compresslevel=1) as package:
        for image in [*engines, "launcher"]:
            target = "build/engine-" + image
            subprocess.run(["make", "TOOLCHAIN=" + toolchain, "TARGET=" + target,
                            "WORKSPACE=" + str(workspace), "ROMFS=build/engine-romfs",
                            "RUST_TARGET_DIR=" + str(ROOT / "target/switch"),
                            target + ".nro"], cwd=SWITCH, check=True,
                           env=environment(image, engines))
            file = "crysirror.nro" if image == "launcher" else f"engines/{image}.nro"
            report(image, SWITCH / (target + ".nro"))
            package.write(SWITCH / (target + ".nro"), "switch/CrySirror/" + file)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("platform", choices=["psv", "switch"])
    parser.add_argument("images", nargs="*", help="adapter IDs, e.g. kid leaf kid+leaf")
    parser.add_argument("--list", action="store_true")
    parser.add_argument("--toolchain", default=TOOLCHAIN)
    args = parser.parse_args()
    if args.list:
        print(" ".join(sorted(available())))
        return
    try:
        engines = profiles(args.images)
    except ValueError as error:
        parser.error(str(error))
    extension = "vpk" if args.platform == "psv" else "zip"
    output = ROOT / "target/console-images" / f"crysirror-{args.platform}.{extension}"
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        staging = Path(tmp) / output.name
        (vita if args.platform == "psv" else switch)(staging, engines, args.toolchain)
        staging.replace(output)
    print(output)


if __name__ == "__main__":
    main()
