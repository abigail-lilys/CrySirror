"""Compare two outputs from framework_icall_inventory without normalizing overloads."""

import argparse
import csv
from collections import Counter
from pathlib import Path


def inventory(folder: Path, version: str, standalone=False):
    path = folder / ("bindings.tsv" if standalone else f"{version}.tsv")
    rows = {}
    with path.open(encoding="utf-8", newline="") as data:
        for module, mvid, token, state in csv.reader(data, delimiter="\t"):
            if (module, mvid, token, state) == ("module", "mvid", "token", "binding"):
                continue
            key = (module, mvid, token)
            if key in rows or state not in ("candidate", "unbound", "native-unavailable"):
                raise ValueError(f"{path}: unexpected or duplicate row {key} {state}")
            rows[key] = state
    if standalone:
        # missing.txt is a distinct display-name list. Same-arity overloads
        # collapse there, so only use the full MethodDef key for comparison.
        if not rows:
            raise ValueError(f"{path}: empty method inventory")
        return rows
    missing = (folder / f"{version}.missing").read_text(encoding="utf-8").splitlines()
    count = sum(status == "unbound" for status in rows.values())
    if not rows or len(missing) != count:
        raise ValueError(f"{path}: found {count} unbound rows, {len(missing)} names")
    return rows


def fallback_sources(folder, rows):
    path = folder / "fallbacks.tsv"
    if not path.exists():
        return None
    sources = {}
    with path.open(encoding="utf-8", newline="") as data:
        reader = csv.reader(data, delimiter="\t")
        if next(reader, []) != ["module", "mvid", "token", "source"]:
            raise ValueError(f"{path}: invalid header")
        for module, mvid, token, kind in reader:
            key = (module, mvid, token)
            if key not in rows or key in sources or kind not in (
                "typed-zero", "serialized-state", "constant", "vt-disabled",
                "vt-request-validation", "primitive-geometry",
            ):
                raise ValueError(f"{path}: invalid fallback registration {key} {kind}")
            sources[key] = kind
    return Counter(sources.values())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("result", type=Path)
    parser.add_argument("--version", default="2018.2.21f1")
    parser.add_argument("--standalone", action="store_true",
                        help="compare two standalone_framework directories containing bindings.tsv")
    parser.add_argument("--require-zero", action="store_true",
                        help="require no unbound methods, independent of behavioral coverage")
    args = parser.parse_args()
    before = inventory(args.reference, args.version, args.standalone)
    after = inventory(args.result, args.version, args.standalone)
    changed = before.keys() ^ after.keys()
    if changed:
        raise SystemExit(f"{len(changed)} changed MethodDef identities, first {min(changed)}")
    regressions = sum(before[k] == "candidate" and v != "candidate" for k, v in after.items())
    prior = sum(v == "unbound" for v in before.values())
    current = sum(v == "unbound" for v in after.values())
    print(f"{args.version} same {len(after)} module/MVID/token identities, "
          f"unbound {prior} -> {current}, regressions {regressions}")
    if args.standalone:
        print(f"native-unavailable {sum(v == 'native-unavailable' for v in after.values())}")
        for folder, rows in [(args.reference, before), (args.result, after)]:
            fallback = fallback_sources(folder, rows)
            detail = "not recorded" if fallback is None else str(dict(fallback))
            print(f"{folder.name} fallback registrations {detail}")
    if regressions or (args.require_zero and current):
        raise SystemExit(1)


if __name__ == "__main__":
    main()
