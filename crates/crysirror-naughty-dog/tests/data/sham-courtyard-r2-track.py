#!/usr/bin/env python3
"""Emit normal controller input. The independent archived v16/v18 track stays unchanged."""
import argparse
import json
from pathlib import Path

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--first-ledge", action="store_true")
opts = parser.parse_args()
rows = json.loads(Path(__file__).with_name("sham-vista-courtyard-combat.json").read_text())
for e in rows:
    if e["frame"] >= 15921 and "v" in e.get("pressed", []) and "t" not in e["pressed"]:
        e["pressed"].append("t")  # keep Triangle pickups; R2 is the disc's reload button
if opts.first_ledge:
    rows = [e for e in rows if e["frame"] < 21432]
    for frame, down in [
        (21432, ["page_down"]), (21472, ["w"]), (21630, []),
        (21690, ["page_down"]), (21732, ["w"]), (21800, ["w", "space"]),
        (21801, ["w"]), (21865, []), (21925, ["space"]), (21926, []), (22050, []),
    ]:
        rows.append({"frame": frame, "down": down, "pressed": [k for k in down if k == "space"]})
print(json.dumps(rows, separators=(",", ":")))
