# SPDX-License-Identifier: MPL-2.0
"""Check the guest KERNEL32 code-page ABI against NLS file headers."""
import argparse
import json
from pathlib import Path
import struct
from tempfile import TemporaryDirectory

from wininet_replay import run_project


def expected(directory):
    # Default set exercises every Japanese pseudo-identifier and the common
    # DBCS, EBCDIC, single-byte and Unicode families without external files.
    pages = {
        37: (1, 0x6f, []), 437: (1, 63, []), 1252: (1, 63, []),
        932: (2, 63, [0x81, 0x9f, 0xe0, 0xfc]),
        936: (2, 63, [0x81, 0xfe]), 949: (2, 63, [0x81, 0xfe]),
        950: (2, 63, [0x81, 0xfe]),
        1361: (2, 63, [0x84, 0xd3, 0xd8, 0xde, 0xe0, 0xf9]),
        65000: (5, 63, []), 65001: (4, 63, []),
    }
    if directory:
        inputs = sorted(directory.glob("c_*.nls"))
        if not inputs:
            raise ValueError(f"No c_*.nls reference tables in {directory}")
        for path in inputs:
            with path.open("rb") as table:
                header = table.read(26)
            length, page, width, replacement = struct.unpack_from("<4H", header)
            if length != 13 or replacement > 255 or page != int(path.stem[2:]):
                raise ValueError(f"Unexpected NLS metadata in {path}")
            pages[page] = width, replacement, list(header[14:26])
    for pseudo in range(4):
        pages[pseudo] = pages.get(10001, pages[932]) if pseudo == 2 else pages[932]
    return [[page, width, default, ranges + [0] * (12 - len(ranges))]
            for page, (width, default, ranges) in sorted(pages.items())]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("player", type=Path)
    parser.add_argument("--nls-dir", type=Path)
    args = parser.parse_args()
    rows = expected(args.nls_dir)
    script = Path(__file__).with_name("win32_nls_probe.rb").read_text().replace(
        "NLS_EXPECTATIONS", json.dumps(rows))
    profiles = [("XP", "RGSS104E.dll", "rxdata"), ("VX", "RGSS202E.dll", "rvdata"),
                ("Ace", "System\\RGSS301.dll", "rvdata2")]
    with TemporaryDirectory() as tmp:
        for name, library, ext in profiles:
            run_project(args.player.resolve(), Path(tmp, name), library, ext, "", False, script)
            print(f"{name}: {len(rows)} code-page records passed", flush=True)


if __name__ == "__main__":
    main()
