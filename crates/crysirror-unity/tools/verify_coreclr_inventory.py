# SPDX-License-Identifier: MPL-2.0
"""Compare CoreClrCallSurvey stdout with the standalone_coreclr inventory directory."""

import argparse
import csv
from collections import Counter
from pathlib import Path


def rows(path):
    with path.open(encoding="utf-8-sig", newline="") as stream:
        return list(csv.DictReader(stream, delimiter="\t"))


def identities(entries, kind):
    keys = ("module", "mvid", "token") + (("field",) if kind == "table" else ())
    return Counter(tuple(row[key] for key in keys) for row in entries)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("calls", type=Path)
    parser.add_argument("inventory", type=Path)
    parser.add_argument("--list-exact", action="store_true")
    args = parser.parse_args()
    source = [r for r in rows(args.calls) if r["module"].startswith("UnityEngine.")
              and r["module"].endswith("Module.dll")]
    if not source:
        parser.error("no UnityEngine module calls found")
    failed = False
    for filename, kind in (("tables", "table"), ("imports", "pinvoke"), ("bindings", "icall")):
        expected = [r for r in source if r["kind"] == kind]
        actual = rows(args.inventory / (filename + ".tsv"))
        want, got = identities(expected, kind), identities(actual, kind)
        print(filename, "expected", len(expected), "actual", len(actual),
              "modules", len({r["mvid"] for r in actual}))
        if want != got:
            failed = True
            print("missing", (want - got).most_common(3))
            print("surplus", (got - want).most_common(3))
        if kind == "table":
            exact = [r for r in actual if r["coreclr_bridge"] == "exact"]
            print("exact", len(exact))
            if args.list_exact:
                for row in exact:
                    print(row["owner"] + "." + row["name"])
    return int(failed)


if __name__ == "__main__":
    raise SystemExit(main())
