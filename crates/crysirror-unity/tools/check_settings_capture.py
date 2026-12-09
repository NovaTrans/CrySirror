#!/usr/bin/env python3
"""Check the AI SSAO checkbox before its click, after its click and after restart."""
import argparse
from pathlib import Path
import xml.etree.ElementTree as ET

from PIL import Image


def checkbox(path):
    with Image.open(path) as frame:
        if frame.size != (1920, 1080):
            raise ValueError(f"{path}: expected the 1920x1080 settings capture")
        return frame.convert("RGB").crop((629, 705, 644, 721))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("before", "after", "restored", "settings_xml"):
        parser.add_argument(arg, type=Path)
    args = parser.parse_args()
    before, after, restored = map(checkbox, (args.before, args.after, args.restored))
    if before.tobytes() == after.tobytes():
        raise ValueError("the recorded click did not visibly change SSAO")
    if restored.tobytes() != after.tobytes():
        raise ValueError("the checkbox changed on restart")
    if ET.parse(args.settings_xml).findtext(".//SSAO") != "False":
        raise ValueError("the settings file did not persist SSAO=False")
    print(f"SSAO center pixel {before.getpixel((7, 7))} -> {after.getpixel((7, 7))}; all 240 pixels matched on restart")


if __name__ == "__main__":
    main()
