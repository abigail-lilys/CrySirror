#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Run the Unity 6 Linux Mono AudioSettings test with an authored AudioManager."""
import argparse
import os
from pathlib import Path
import re
import subprocess
import tempfile

from lifecycle_smoke import container, i32, leaf, structure


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path, help="crysirror-unity libtest executable")
    parser.add_argument("version")
    parser.add_argument("managed", type=Path)
    args = parser.parse_args()
    if not re.fullmatch(r"6000\.[0-7]\.\d+[fp]\d+", args.version):
        parser.error("use the exact 6000.0–6000.7 player version")
    fields = {
        "Default Speaker Mode": 2,
        "m_SampleRate": 48000,
        "m_DSPBufferSize": 1024,
        "m_RequestedDSPBufferSize": 512,
        "m_RealVoiceCount": 28,
        "m_VirtualVoiceCount": 160,
    }
    if int(args.version.split(".")[1]) >= 5:
        fields.update(m_AudioFoundation=0, m_OutputChannelLayout=6, m_OutputSamplingRate=44100)
    tree = structure("AudioManager", "Base", *(leaf("int", key, 4) for key in fields),
                     leaf("bool", "m_DisableAudio", 1, True))
    blob = container(args.version, 22, 24, [(1, 11, tree, i32(*fields.values(), 1))])
    with tempfile.TemporaryDirectory(prefix="crysirror-audio-") as root:
        data = Path(root) / "Smoke_Data"
        modules = data / "Managed"
        modules.mkdir(parents=True)
        for name in ("Unity.Scripting", "UnityEngine.ManagedKernelModule",
                     "UnityEngine.ScriptingModule", "UnityEngine.CoreModule", "UnityEngine.AudioModule"):
            path = args.managed / (name + ".dll")
            if path.is_file():
                (modules / path.name).symlink_to(path.resolve())
        (data / "globalgamemanagers").write_bytes(blob)
        env = dict(os.environ, UNITY_FRAMEWORK_DIR=str(modules), UNITY_FRAMEWORK_VERSION=args.version)
        subprocess.run([args.binary.resolve(), "--ignored", "--nocapture",
                        "original_audio_configuration"], env=env, check=True)


if __name__ == "__main__":
    main()
