# SPDX-License-Identifier: MPL-2.0
"""Generate compact UTF-16 lookup pages from Microsoft's published bestfit932.txt."""
import argparse
from hashlib import sha256
from pathlib import Path
from struct import pack, unpack_from, iter_unpack

DIGEST = "2614cfea35c3c86c41d33198793a84ca44edee3cf0ee0013a61a43fba4ece331"
DEST = Path(__file__).resolve().parents[1] / "src/nls"


def mappings(data):
    if sha256(data).hexdigest() != DIGEST:
        raise ValueError("unexpected WindowsBestFit source revision")
    rows = (line.split(b";")[0].split() for line in data.split(b"\n"))
    src = iter([row for row in rows if row])
    decode, encode = [0x30fb] * 65536, [0x3f] * 65536
    def records(tag, table, base=0):
        name, count = next(src)
        assert name == tag
        for _ in range(int(count)):
            key, value = next(src)
            table[base + int(key, 0)] = int(value, 0)
    assert next(src) == [b"CODEPAGE", b"932"]
    assert next(src) == [b"CPINFO", b"2", b"0x3f", b"0x30fb"]
    records(b"MBTABLE", decode)
    name, count = next(src)
    assert name == b"DBCSRANGE"
    for _ in range(int(count)):
        first, last = next(src)
        for lead in range(int(first, 0), int(last, 0) + 1):
            records(b"DBCSTABLE", decode, lead << 8)
    records(b"WCTABLE", encode)
    assert next(src) == [b"ENDCODEPAGE"] and next(src, None) is None
    return decode, encode


def packed(values):
    pages, index = {}, []
    for at in range(0, len(values), 256):
        page = pack("<256H", *values[at:at+256])
        index.append(pages.setdefault(page, len(pages)))
    return bytes(index) + b"".join(pages)


def compare_nls(path):
    """Check shipped page lookup results against an independent Windows NLS file."""
    words = [word for (word,) in iter_unpack("<H", path.read_bytes())]
    if words[1] != 932:
        raise ValueError("expected a CP932 NLS file")
    mb = words[0] + 1
    wc = mb + words[mb - 1]
    db = mb + 258
    def lookup(data, key):
        offset = 256 + (data[key >> 8] * 256 + (key & 255)) * 2
        return unpack_from("<H", data, offset)[0]
    enc = (DEST / "cp932-encode.bin").read_bytes()
    dec = (DEST / "cp932-decode.bin").read_bytes()
    for key in range(65536):
        if lookup(enc, key) != words[wc + key]:
            raise ValueError(f"UTF-16 mismatch at {key:#x}")
    checked = 0
    for first in range(256):
        lead_offset = words[db + first]
        if lead_offset:
            pairs = ((first * 256 + trail, words[db + lead_offset + trail]) for trail in range(256))
        else:
            pairs = [(first, words[mb + first])]
        for key, value in pairs:
            if lookup(dec, key) != value:
                raise ValueError(f"DBCS mismatch at {key:#x}")
            checked += 1
    print(f"Matched 65536 UTF-16 entries and {checked} single/double-byte entries")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--reference-nls", type=Path, help="independent c_932.nls, e.g. Wine 10.0")
    args = parser.parse_args()
    for name, table in zip(("decode", "encode"), mappings(args.source.read_bytes()), strict=True):
        path = DEST / f"cp932-{name}.bin"
        result = packed(table)
        if args.check:
            if path.read_bytes() != result:
                raise SystemExit(f"stale {path.name}")
        else:
            path.write_bytes(result)
    if args.reference_nls:
        compare_nls(args.reference_nls)
