# SPDX-License-Identifier: MPL-2.0
"""Build the dialect probe projects, run each in the player and compare with the expected table."""
import argparse
import glob
from pathlib import Path
import subprocess

HERE = Path(__file__).resolve().parent


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("binary", type=Path)
    ap.add_argument("out", type=Path)
    args = ap.parse_args()
    out = args.out
    out.mkdir(parents=True, exist_ok=True)
    subprocess.run(["ruby", HERE / "dialect_probe.rb", out], check=True)
    expected = {}
    for line in (out / "expected.tsv").read_text(encoding="utf-8", errors="replace").splitlines():
        label, r18, r19 = line.split("\t")
        expected[label] = (r18, r19)
    failed = 0
    for edition, column in (("XP", 0), ("VX", 0), ("Ace", 1)):
        state = out / ("qa-" + edition)
        with (out / (edition + ".log")).open("w") as log:
            subprocess.run([args.binary, "play", out / edition, "--headless", "--no-audio", "--frames", "120",
                            "--data-dir", state], stdout=subprocess.DEVNULL, stderr=log, timeout=120, check=True)
        result, = glob.glob(str(state / "**" / "probe.txt"), recursive=True)
        rows = [l.split("\t", 1) for l in Path(result).read_text(encoding="utf-8", errors="replace").splitlines()]
        bad = []
        for label, got in rows:
            want = expected[label][column]
            ok = want == "ANY" or got == want or (want in ("SYNTAX", "NoMethodError", "NameError") and got.startswith("ERR"))
            if not ok:
                bad.append((label, want, got))
        print(f"{edition}: {len(rows) - len(bad)}/{len(rows)}")
        for b in bad:
            print("  ", b)
        failed += len(bad)
    raise SystemExit(1 if failed else 0)


if __name__ == "__main__":
    main()
