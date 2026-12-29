#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Run standalone Unity DLL behaviour probes without opening a game or using player data."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]


def check(binary, env, pattern, expected=1):
    result = subprocess.run([binary, pattern, "--ignored", "--nocapture"], env=env,
                            text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    if result.returncode or f"test result: ok. {expected} passed;" not in result.stdout:
        raise SystemExit(result.stdout)
    print(env["UNITY_TEST_VERSION"], pattern, expected, "passed", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path, help="crysirror-unity --lib test executable")
    parser.add_argument("version", choices=["2018.1.9f2", "2018.2.21f1",
                                            "2019.1.15f1", "2019.2.23f1", "2019.3.17f1",
                                            "2019.4.9f1", "2023.1.22f1", "2023.2.22f1"])
    parser.add_argument("managed", type=Path)
    parser.add_argument("--font", type=Path, help="TrueType font for 2019.1 and .2")
    parser.add_argument("--netstandard", type=Path, help="Mono netstandard facade for 2023.2")
    args = parser.parse_args()
    md = args.managed.resolve()
    v = args.version
    with tempfile.TemporaryDirectory(prefix="crys-unity-mono-") as temp:
        out = Path(temp)
        env = dict(os.environ, UNITY_FRAMEWORK_DIR=str(md), UNITY_FRAMEWORK_VERSION=v,
                   UNITY_MODULES_2019=str(md), UNITY_TEST_VERSION=v, SRP_TEST_VERSION=v,
                   GUI_TEST_VERSION=v, GUI_MODULES=str(md), LEGACY_GUI_PROBES=temp,
                   VFX_MODULES=str(md), VFX_TEST_VERSION=v, UNITY_VP8_PROBE=str(out / "frames.webm"),
                   UNITY_EVENT_PROBE_2019=str(out / "Unity.RuntimeTests.dll"))

        def compile_probe(source, dest, modules, flags=()):
            refs = [f"-r:{md / ('UnityEngine.' + name + 'Module.dll')}" for name in modules]
            subprocess.run(["mcs", "-target:library", *flags, *refs, f"-out:{out / dest}",
                            str(ROOT / source)], check=True)

        def test(pattern, expected=1):
            check(args.binary.resolve(), env, pattern, expected)

        if v.startswith(("2018.", "2019.")):
            test("original_readback_buffer_slice_lifetime")
            if v.startswith("2018."):
                return
        if v.startswith("2023."):
            test("original_material_", 4)
            test("camera::modern_", 8)
            test("mesh::modern_", 19)
            test("renderer::modern_bounds::", 1)
            test("renderer::modern_skin_bones::", 1)
            if v.startswith("2023.1."):
                return
            if not args.netstandard:
                parser.error("2023.2 requires --netstandard")
            flags = ["-define:VFX_2023_2", f"-r:{args.netstandard}"]
        else:
            minor = int(v.split(".")[1])
            flags = ["-define:VFX_EXPERIMENTAL"] if minor <= 2 else []
            if minor <= 2:
                if not args.font:
                    parser.error("2019.1 and 2019.2 require --font")
                env["GUI_FONT"] = str(args.font)
                compile_probe("tests/fixtures/LegacyGuiHarness.cs", "gui.dll",
                              ["Core", "TextRendering", "IMGUI"])
                test("legacy_gui::tests::managed_components")
            if minor in (2, 3):
                test("managed_2019_win64_jni")
            input_flags = ["-unsafe"]
            if minor == 1:
                input_flags.append("-define:INPUT_2019_1")
            compile_probe("tools/NativeEvents2019.cs", "Unity.RuntimeTests.dll",
                          ["Input", "Core"], input_flags)
            test("installed_kks_native_event_buffer_2019")
            if minor >= 2:
                test("managed_2019_dsp_graph")
            if minor >= 3:
                test("installed_kks_sprite_data_tables")
            subprocess.run(["ffmpeg", "-nostdin", "-loglevel", "error", "-f", "lavfi",
                            "-i", "testsrc2=size=64x64:rate=5:duration=1", "-an", "-c:v",
                            "libvpx", "-threads", "1", env["UNITY_VP8_PROBE"]], check=True)
            test("installed_kks_2019_pull_video")
            test("managed_2019_batch_bounds")
            test("installed_kks_2019_srp_submits")
            test("installed_kks_2019_cull_writes")
        # The original 2023.2 VFXModule grants Unity.RuntimeTests access
        # to its Reinit(bool) overload and internal simulation clock.
        probe = "Unity.RuntimeTests.dll" if v.startswith("2023.") else "VfxValues.dll"
        compile_probe("tests/fixtures/VfxValues.cs", probe, ["Core", "VFX"], flags)
        if probe != "VfxValues.dll":
            (out / probe).rename(out / "VfxValues.dll")
        test("vfx::tests::managed_values")


if __name__ == "__main__":
    main()
