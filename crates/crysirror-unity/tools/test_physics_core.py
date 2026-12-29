#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Exercise the Unity 6 physics and PlayerLoop harness against a player's Managed directory."""
import argparse
import os
from pathlib import Path
import re
import subprocess
import tempfile


SOURCE = Path(__file__).resolve().parents[1] / "tests/fixtures/PhysicsCoreBodies.cs"
TEST = "native::bind::physics2d::low_level::dynamics::tests::original_physics_core_bodies"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path, help="crysirror-unity --lib test executable")
    parser.add_argument("version", help="exact player version, for example 6000.7.0f1")
    parser.add_argument("managed", type=Path, help="original player Managed directory")
    parser.add_argument("--workers", type=int, choices=(1, 2),
                        help="limit the Rayon pool and check the live simulation worker count")
    args = parser.parse_args()
    version = re.fullmatch(r"6000\.([3-7])\.\d+[abfp]\d+", args.version)
    if not version:
        parser.error("expected Unity 6000.3 through 6000.7")
    minor = int(version[1])
    md = args.managed.resolve()
    modules = ["Core", "PhysicsCore2D" if minor >= 5 else "Physics2D"]
    if (md / "UnityEngine.ManagedKernelModule.dll").is_file():
        modules.append("ManagedKernel")
    if minor >= 6 and not (md / "UnityEngine.BurstModule.dll").is_file():
        parser.error("the transform job producer needs the matching UnityEngine.BurstModule.dll")
    flags = [f"-define:{name}" for since, name in
             [(5, "CORE2D"), (6, "WIND_INPUT"), (7, "COUNTS")] if minor >= since]
    if args.workers:
        flags.append(f"-define:POOL_{args.workers}")
    refs = [f"-r:{md / f'UnityEngine.{name}Module.dll'}" for name in modules]
    with tempfile.TemporaryDirectory(prefix="physics-core-") as temp:
        harness = Path(temp) / "PhysicsCoreBodies.dll"
        subprocess.run(["mcs", "-target:library", *flags, *refs, "-r:Facades/netstandard",
                        f"-out:{harness}", str(SOURCE)], check=True)
        env = dict(os.environ, UNITY_FRAMEWORK_DIR=str(md), UNITY_FRAMEWORK_VERSION=args.version,
                   UNITY_BODY_HARNESS=str(harness))
        if args.workers:
            env["RAYON_NUM_THREADS"] = str(args.workers)
        result = subprocess.run([args.binary.resolve(), "--ignored", "--exact", TEST, "--nocapture"],
                                env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        print(result.stdout, end="")
        if result.returncode or "test result: ok. 1 passed;" not in result.stdout:
            raise SystemExit(f"{args.version} did not pass the original physics module test")


if __name__ == "__main__":
    main()
