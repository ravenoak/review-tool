#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 review-tool contributors
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Generate crates/review-core/src/text_tables.rs from the Unicode data files.

Run it as `python3 -I tools/unicode_tables.py --out PATH`, with python3 and the
standard library only. `task unicode` does that into a temp file and diffs it
against the committed file. It needs the network: it downloads two files of the
Unicode Character Database and refuses any whose SHA-256 is not the one pinned
below. To move to a new Unicode version, change VERSION and the two hashes in
one commit, regenerate, and review the diff of the tables.

Two tables come out, both sorted, merged inclusive ranges of code points:

- ESCAPE_RANGES: what `escape_text` writes as `\\u{hex}`: general category Cf,
  Zl or Zp, every Zs but U+0020, and Default_Ignorable_Code_Point. The C0 and C1
  controls, DEL and the backslash are not in it: `escape_text` handles them in
  code, and this script refuses a table that holds one.
- COMBINING_MARK_RANGES: general category Mn, Mc or Me (every mark), for `raw`.
  Mc is in because a spacing mark such as a Devanagari vowel sign also draws on
  the character before it when it starts a text. LEGACY_MARK_BLOCKS, the five
  blocks the first block list of `raw` named, are joined in whole, so the
  reserved code points in them stay escaped (P4).

The downloaded bytes are data, never code: they are parsed as text and nothing
in them is run.
"""

import argparse
import hashlib
import sys
import urllib.request

VERSION = "18.0.0"
BASE_URL = f"https://www.unicode.org/Public/{VERSION}/ucd/"
# file name -> SHA-256 of the file, computed from a download of the version above.
PINNED = {
    "UnicodeData.txt": "0736451de439ae7baf1425136617da495e09ee5afbe6e394374db7009ea08950",
    "DerivedCoreProperties.txt": "09c928886a178fcafd93c29e4bd59073a058e5a100b716d425cb563ab50f68c9",
}
# The blocks of combining marks that `raw` escaped by block before the table was
# generated (issue #6). They are unioned into COMBINING_MARK_RANGES whole, so
# the table never escapes less than that list did (P4): a code point reserved in
# one of these blocks is where a future mark will land, and a leading one would
# draw on the `+` or `-` before it as soon as it is assigned.
LEGACY_MARK_BLOCKS = [
    (0x0300, 0x036F),  # Combining Diacritical Marks
    (0x1AB0, 0x1AFF),  # Combining Diacritical Marks Extended
    (0x1DC0, 0x1DFF),  # Combining Diacritical Marks Supplement
    (0x20D0, 0x20FF),  # Combining Diacritical Marks for Symbols
    (0xFE20, 0xFE2F),  # Combining Half Marks
]
MAX_BYTES = 16 * 1024 * 1024  # a sanity bound: the files are 1 to 3 MB
MAX_CODE_POINT = 0x10FFFF


def fetch(name):
    """The text of one pinned file, checked against its hash."""
    with urllib.request.urlopen(BASE_URL + name, timeout=60) as response:
        data = response.read(MAX_BYTES + 1)
    if len(data) > MAX_BYTES:
        sys.exit(f"{name}: more than {MAX_BYTES} bytes")
    digest = hashlib.sha256(data).hexdigest()
    if digest != PINNED[name]:
        sys.exit(f"{name}: sha256 {digest} is not the pinned {PINNED[name]}")
    return data.decode("utf-8")


def merge(ranges):
    """Sorted inclusive ranges, with overlapping and touching ones joined."""
    merged = []
    for lo, hi in sorted(ranges):
        if merged and lo <= merged[-1][1] + 1:
            merged[-1] = (merged[-1][0], max(merged[-1][1], hi))
        else:
            merged.append((lo, hi))
    return merged


def categories(unicode_data):
    """General category -> list of (lo, hi), from UnicodeData.txt."""
    by_category = {}
    first = None
    for line in unicode_data.splitlines():
        if not line.strip():
            continue
        fields = line.split(";")
        cp, name, category = int(fields[0], 16), fields[1], fields[2]
        if first is not None and not name.endswith(", Last>"):
            sys.exit(f"U+{cp:04X}: a First> line is not followed by its Last>")
        if name.endswith(", First>"):
            first = cp
            continue
        lo = cp
        if name.endswith(", Last>"):
            if first is None:
                sys.exit(f"U+{cp:04X}: a Last> line with no First>")
            lo, first = first, None
        by_category.setdefault(category, []).append((lo, cp))
    if first is not None:
        sys.exit("a First> line at the end of the file has no Last>")
    return by_category


def property_ranges(derived, wanted):
    """The ranges of one property, from DerivedCoreProperties.txt."""
    ranges = []
    for line in derived.splitlines():
        data = line.split("#", 1)[0].strip()
        if not data:
            continue
        span, name = (part.strip() for part in data.split(";", 1))
        if name != wanted:
            continue
        lo, _, hi = span.partition("..")
        ranges.append((int(lo, 16), int(hi or lo, 16)))
    return ranges


def build(unicode_data, derived):
    cats = categories(unicode_data)
    # Every Zs but U+0020, which stays as it is.
    spaces = [r for r in cats.get("Zs", []) if r != (0x20, 0x20)]
    if len(spaces) != len(cats.get("Zs", [])) - 1:
        sys.exit("U+0020 is not a Zs range of its own")
    escape = spaces
    for category in ("Cf", "Zl", "Zp"):
        escape += cats.get(category, [])
    escape += property_ranges(derived, "Default_Ignorable_Code_Point")
    escape = merge(escape)
    marks = merge(
        cats.get("Mn", []) + cats.get("Mc", []) + cats.get("Me", []) + LEGACY_MARK_BLOCKS
    )
    for name, table in (("escape", escape), ("combining mark", marks)):
        if not table:
            sys.exit(f"the {name} table is empty")
        if table[-1][1] > MAX_CODE_POINT:
            sys.exit(f"the {name} table passes U+10FFFF")
        # A surrogate is not a scalar value: Rust's char cannot hold one.
        if any(lo <= 0xDFFF and hi >= 0xD800 for lo, hi in table):
            sys.exit(f"the {name} table holds a surrogate")
    # The C0 and C1 controls, DEL and the backslash are handled in code, and
    # must not be here, or `escape_text` would escape them twice over.
    if any(lo < 0xA0 for lo, _ in escape):
        sys.exit("the escape table holds a code point below U+00A0")
    return escape, marks


def render(escape, marks, hashes):
    out = [
        f"// @generated by tools/unicode_tables.py from Unicode {VERSION}.",
        "// Do not edit by hand: change the script and run `task unicode`.",
        "//",
        "// Sources, each checked against the SHA-256 pinned in the script:",
    ]
    for name, digest in hashes.items():
        out.append(f"// - {BASE_URL}{name}")
        out.append(f"//   sha256 {digest}")
    out += [
        "//",
        "// Sorted, merged, inclusive ranges of code points, with no overlap.",
        "",
        f"/// What `escape_text` writes as `\\u{{hex}}` (Unicode {VERSION}): general",
        "/// category Cf, Zl or Zp, every Zs but U+0020, and",
        "/// Default_Ignorable_Code_Point. The C0 and C1 controls, DEL and the",
        "/// backslash are handled in code and are not here.",
        "pub(crate) const ESCAPE_RANGES: &[(u32, u32)] = &[",
    ]
    out += [f"    (0x{lo:04x}, 0x{hi:04x})," for lo, hi in escape]
    out += [
        "];",
        "",
        f"/// General category Mn, Mc or Me (Unicode {VERSION}): the marks that draw on",
        "/// the character before them, and the five legacy combining-mark blocks whole",
        "/// (reserved code points included, so no escape is ever dropped).",
        "pub(crate) const COMBINING_MARK_RANGES: &[(u32, u32)] = &[",
    ]
    out += [f"    (0x{lo:04x}, 0x{hi:04x})," for lo, hi in marks]
    out += ["];", ""]
    return "\n".join(out)


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--out", required=True, help="the Rust file to write")
    args = parser.parse_args()
    texts = {name: fetch(name) for name in PINNED}
    escape, marks = build(texts["UnicodeData.txt"], texts["DerivedCoreProperties.txt"])
    with open(args.out, "w", encoding="utf-8", newline="\n") as f:
        f.write(render(escape, marks, PINNED))
    print(
        f"wrote {args.out}: {len(escape)} escape ranges, {len(marks)} combining mark ranges",
        file=sys.stderr,
    )


if __name__ == "__main__":
    main()
