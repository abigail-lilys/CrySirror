#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Exercise Unity's original Mono profiler getters using a crysirror-unity --lib test binary."""
import argparse
import os
from pathlib import Path
import re
import subprocess
import tempfile

TARGETS = {"win32": 5, "win64": 19, "linux64": 24, "macos": 2}


def declarations(image):
    """Use actual internal calls, excluding obsolete managed wrappers."""
    dump = subprocess.check_output(["monodis", "--method", str(image)], text=True,
                                   errors="replace")
    owner = None
    found = set()
    for line in dump.splitlines():
        if line.startswith("########## "):
            owner = line.split(" ", 1)[1]
        if owner not in ("UnityEngine.Profiler", "UnityEngine.Profiling.Profiler"):
            continue
        if "internalcall" in line:
            match = re.search(r" (\w+) \(", line)
            if match:
                found.add((owner, match[1]))
    return found


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("version")
    parser.add_argument("target", choices=TARGETS)
    parser.add_argument("managed", type=Path)
    parser.add_argument("--netstandard", type=Path, help="Netstandard facade for mcs")
    parser.add_argument("--player", type=Path,
                        help="2019.1.15f1 Win64 nondevelopment Mono UnityPlayer.dll")
    args = parser.parse_args()
    directory = args.managed.resolve()
    image = directory / "UnityEngine.CoreModule.dll"
    if not image.is_file():
        image = directory / "UnityEngine.dll"
    decl = declarations(image)
    names = {name for _, name in decl}
    if not {"get_usedHeapSize", "get_usedHeapSizeLong"} & names:
        parser.error("no profiler heap query in this assembly")
    snapshot = args.version == "2019.1.15f1" and args.target == "win64"
    if args.player and not snapshot:
        parser.error("--player requires 2019.1.15f1 win64")
    flags = []
    if any(owner == "UnityEngine.Profiler" for owner, _ in decl):
        flags.append("LEGACY_TYPE")
    if "get_usedHeapSizeLong" not in names:
        flags.append("LEGACY_SIZES")
    if "get_usedHeapSize" in names:
        flags.append("HAS_SHORT_HEAP")
    if {"GetMonoUsedSize", "GetMonoUsedSizeLong"} & names:
        flags.append("HAS_MONO")
    if {"GetTotalAllocatedMemory", "GetTotalAllocatedMemoryLong"} & names:
        flags.append("HAS_TOTALS")
    if "InternalGetTotalFragmentationInfo" in names:
        flags.append("FRAGMENTATION")
    if snapshot:
        flags.append("SNAPSHOT_2019_1")
    references = [image, *directory.glob("UnityEngine.ManagedKernelModule.dll")]
    if args.netstandard:
        references.append(args.netstandard.resolve())
    with tempfile.TemporaryDirectory(prefix="unity-memory-") as temp:
        probe = Path(temp) / "ProfilerMemory.dll"
        subprocess.run(["mcs", "-target:library", "-define:" + ",".join(flags),
                        *["-r:" + str(f) for f in references], "-out:" + str(probe),
                        str(Path(__file__).with_name("ProfilerMemory.cs"))], check=True)
        env = dict(os.environ, UNITY_FRAMEWORK_DIR=str(directory),
                   UNITY_FRAMEWORK_VERSION=args.version,
                   UNITY_MEMORY_HARNESS=str(probe), UNITY_MEMORY_FLAGS=",".join(flags),
                   UNITY_MEMORY_PLATFORM=str(TARGETS[args.target]))
        tests = ["original_memory_queries"]
        if args.player:
            env["UNITY_MEMORY_PLAYER"] = str(args.player.resolve())
            tests.append("original_2019_1_profiler_dispatch")
        for test in tests:
            name = "native::bind::instrument::memory_tests::" + test
            result = subprocess.run([str(args.binary.resolve()), "--ignored", "--exact",
                                     "--nocapture", name], env=env, text=True,
                                    stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            print(result.stdout, end="")
            if result.returncode or "test result: ok. 1 passed;" not in result.stdout:
                raise SystemExit(f"{name} did not pass")


if __name__ == "__main__":
    main()
