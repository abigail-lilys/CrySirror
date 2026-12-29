#!/usr/bin/env python3
"""Build a dated YU-RIS / ERIS historical inventory from Firstia's changelog."""

import argparse
import csv
import datetime
import pathlib
import re
import urllib.request
from collections import Counter

BASE = "https://yu-ris.net/history/"
PAGES = (
    ("beta4", "index.html"),
    ("beta3", "index_b3.html"),
    ("beta2", "index_b2.html"),
    ("beta1", "index_b1.html"),
)
HEADING = re.compile(
    r"^■\s*(\d{4}/\d{2}/\d{2})\s+ver\s*(\d+(?:\.\d+)+)"
    r"(?:/(\d+(?:\.\d+)+))?(?=$|\s)", re.I
)
METAL = {
    ("2009-04-22", "0.285", "0.85"),
    ("2010-05-16", "0.292", "0.92"),
    ("2014-11-05", "0.466", "0.19"),
    ("2021-10-31", "0.479", "0.14"),
    ("2026-09-30", "0.495", "0.32"),
}


def parse(page, family, url):
    for line in page.splitlines():
        line = line.strip()
        if not re.match(r"^■\s*\d{4}/", line):
            continue
        match = HEADING.match(line)
        if not match:
            raise ValueError(f"Unrecognized dated release heading on {url}: {line!r}")
        date, yuris, eris = match.groups()
        date = datetime.date.fromisoformat(date.replace("/", "-")).isoformat()
        eris = eris or ""
        verified = (date, yuris, eris) in METAL
        loose = (
            "metal_title_and_dialogue" if verified else
            "native_eleven_scoped_yst_routes" if yuris == "0.276" else
            "unverified"
        )
        sample = (
            "official_eris_distribution" if verified else
            "official_yst_demo_bundle" if yuris == "0.276" else
            "not_identified"
        )
        yield (date, family, yuris, eris, sample, loose, "unverified", "unverified", url)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=pathlib.Path)
    args = parser.parse_args()
    rows = []
    for family, filename in PAGES:
        url = BASE + filename
        with urllib.request.urlopen(url, timeout=20) as response:
            rows.extend(parse(response.read().decode("cp932"), family, url))
    if len(rows) != len(set(rows)):
        raise ValueError("Identical dated release records found")
    seen = {(date, engine, eris) for date, _, engine, eris, *_ in rows}
    if not METAL <= seen:
        raise ValueError(f"Verified release identifiers missing: {METAL - seen}")
    with args.output.open("w", encoding="utf-8", newline="") as out:
        writer = csv.writer(out, lineterminator="\n")
        writer.writerow((
            "date", "history_page", "yu_ris", "eris", "reference_sample",
            "loose_runtime", "compiled_runtime", "unprotected_package_runtime", "source",
        ))
        writer.writerows(rows)
    print(f"{len(rows)} dated entries; {len({(r[2], r[3]) for r in rows})} "
          f"distinct historical identifier pairs; {len({r[2] for r in rows})} distinct engine labels")
    print(dict(Counter(row[4] for row in rows)))


if __name__ == "__main__":
    main()
