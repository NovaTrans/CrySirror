# SPDX-License-Identifier: MPL-2.0
"""Run the tone composition probe in the editions with Graphics.snap_to_bitmap (VX, Ace)."""
from pathlib import Path
import argparse
from tempfile import TemporaryDirectory
from wininet_replay import run_project


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("player", type=Path)
    args = parser.parse_args()
    script = Path(__file__).with_name("tone_probe.rb").read_text()
    with TemporaryDirectory() as root:
        for name, library, ext in [("VX", "RGSS202E.dll", "rvdata"), ("Ace", r"System\RGSS301.dll", "rvdata2")]:
            run_project(args.player.resolve(), Path(root, name), library, ext, "", False, script)
            print(f"{name}: tone assertions passed", flush=True)


if __name__ == "__main__":
    main()
