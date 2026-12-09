# SPDX-License-Identifier: MPL-2.0
"""Pack Windows code-page tables into shared 256-entry UTF-16 pages.

Input is a directory of NLS code-page files (Wine 10.0 nls/c_*.nls, generated
by Wine's make_unicode from the Unicode Consortium's Microsoft vendor and
WindowsBestFit mappings). CP932 keeps its separately generated tables.
"""
import argparse
from pathlib import Path
from struct import pack, iter_unpack

DEST = Path(__file__).resolve().parents[1] / "src/nls/codepages.bin"


def parse(path):
    raw = path.read_bytes()
    w = [x for (x,) in iter_unpack("<H", raw[:len(raw) & ~1])]
    header = w[0]
    cp, width, def_mb, def_wc = w[1], w[2], w[3], w[4]
    leads = w[7:7 + 6]
    lead_bytes = []
    for pair in leads:
        lo, hi = pair & 0xff, pair >> 8
        if lo == 0 and hi == 0:
            break
        lead_bytes += [lo, hi]
    mb = header + 1
    decode = [def_wc] * 65536
    for b in range(256):
        decode[b] = w[mb + b]
    # Optional glyph table, then DBCS ranges.
    glyphs = w[mb + 256]
    glyph = w[mb + 257:mb + 257 + 256] if glyphs else None
    db = mb + 258 + (256 if glyphs else 0)
    if width == 2:
        for lead in range(256):
            off = w[db + lead]
            if off:
                for trail in range(256):
                    decode[lead << 8 | trail] = w[db + off + trail]
    wc = mb + w[mb - 1]
    # The UTF-16 to code-page table holds bytes for SBCS, words for DBCS.
    encode = list(raw[2 * wc:2 * wc + 65536]) if width == 1 else w[wc:wc + 65536]
    assert len(encode) == 65536, path
    return cp, width, def_mb, def_wc, lead_bytes, decode, encode, glyph


def build(folder):
    pages, pool = {}, []
    def intern(values):
        index = []
        for at in range(0, 65536, 256):
            page = pack("<256H", *values[at:at + 256])
            if page not in pages:
                pages[page] = len(pool)
                pool.append(page)
            index.append(pages[page])
        return index
    entries = []
    for path in sorted(folder.glob("c_*.nls"), key=lambda p: int(p.stem[2:])):
        cp, width, def_mb, def_wc, leads, decode, encode, glyph = parse(path)
        assert cp == int(path.stem[2:]), path
        if cp == 932:
            continue
        if width == 1:
            decode = decode[:256] + [def_wc] * (65536 - 256)
        glyph_page = 0xffff
        if glyph:
            page = pack("<256H", *glyph)
            if page not in pages:
                pages[page] = len(pool)
                pool.append(page)
            glyph_page = pages[page]
        entries.append((cp, width, def_mb, def_wc, glyph_page, leads, intern(decode), intern(encode)))
    out = bytearray(b"CSCP" + pack("<HH", len(entries), len(pool)))
    for cp, width, def_mb, def_wc, glyph, leads, dec, enc in entries:
        out += pack("<HBBHHH", cp, width, len(leads), def_mb, def_wc, glyph)
        out += bytes(leads + [0] * (12 - len(leads)))
        out += pack("<256H", *dec) + pack("<256H", *enc)
    out += b"".join(pool)
    return bytes(out), len(entries), len(pool)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("nls_dir", type=Path)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    data, count, pool = build(args.nls_dir)
    if args.check:
        if DEST.read_bytes() != data:
            raise SystemExit("stale codepages.bin")
    else:
        DEST.write_bytes(data)
    print(f"{count} code pages, {pool} shared pages, {len(data)} bytes")
