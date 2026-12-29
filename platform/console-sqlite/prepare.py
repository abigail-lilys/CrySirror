# SPDX-License-Identifier: MPL-2.0
"""Prepare pinned Cargo source copies for the two newlib targets."""
import hashlib
import os
from pathlib import Path
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
CRATES = {
    ("rustix", "1.1.6"): "e5e76742e5294153d4dde1207dbec5bdd81eef6fabdc0d2118babadabfd858aa",
    ("turso_core", "0.6.1"): "ba8ef95330369724a1829b20dc1b728d644eaeb051891971b5d2b5617337a84b",
}


def prepare(dest, name, version, digest):
    package = f"{name}-{version}"
    patch = HERE / f"{package}.patch"
    fingerprint = hashlib.sha256(patch.read_bytes() + digest.encode()).hexdigest()
    target = dest / package
    stamp = target / ".crysirror-patch"
    if stamp.is_file() and stamp.read_text() == fingerprint:
        return
    cache = Path(os.getenv("CARGO_HOME", Path.home() / ".cargo")) / "registry/cache"
    dest.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=dest) as tmp:
        work = Path(tmp)
        archive = next(cache.glob(f"*/{package}.crate"), None)
        if archive is None:
            archive = work / f"{package}.crate"
            url = f"https://static.crates.io/crates/{name}/{package}.crate"
            subprocess.run(["curl", "-fsSL", "--proto", "=https", url, "-o", archive], check=True)
        if hashlib.sha256(archive.read_bytes()).hexdigest() != digest:
            raise ValueError(f"unexpected checksum for {package}")
        subprocess.run(["tar", "-xzf", archive, "-C", work], check=True)
        src = work / package
        subprocess.run(["patch", "-s", "-p1", "-i", patch], cwd=src, check=True)
        (src / stamp.name).write_text(fingerprint)
        if target.exists():
            if not stamp.is_file():
                raise FileExistsError(f"unmanaged source directory {target}")
            target.rename(work / "old")
        src.rename(target)


if __name__ == "__main__":
    for key, checksum in CRATES.items():
        prepare(Path(sys.argv[1]), *key, checksum)
