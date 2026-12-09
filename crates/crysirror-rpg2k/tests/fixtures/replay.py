# SPDX-License-Identifier: MPL-2.0
"""Build the authored Lantern Road projects (2000 and 2003), drive the desktop
player headless through scripted routes in fresh processes and check the
adapter diagnostics, saves and captures.

    python3 -I replay.py <crysirror binary> <make_fixture binary> <output parent>
"""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile

from PIL import Image


class Track:
    def __init__(self):
        self.t, self.f = [], 40

    def press(self, key, gap=30):
        self.t.append({"frame": self.f, "pressed": [key]})
        self.f += gap

    def walk(self, key, tiles, gap=12):
        # Walking speed 4: eight frames per tile.
        self.t.append({"frame": self.f, "down": [key]})
        self.t.append({"frame": self.f + tiles * 8 - 3, "down": []})
        self.f += tiles * 8 + gap

    def dump(self, path):
        path.write_text(json.dumps(sorted(self.t, key=lambda e: e["frame"])))
        return path


def opening(t):
    t.press("enter", 110)                       # New Game
    t.walk("up", 1)
    t.press("enter", 120)                       # talk to the guide
    t.press("enter", 60)                        # choose "Yes"
    t.press("enter", 80)                        # close the variable message


def run(binary, project, out, name, frames, track, data):
    cmd = [binary, "play", project, "--headless", "--no-audio", "--frames", str(frames),
           "--data-dir", data, "--capture", out / (name + ".png")]
    if track:
        cmd += ["--input-track", track]
    with (out / (name + ".json")).open("w") as report, (out / (name + ".log")).open("w") as log:
        subprocess.run(cmd, stdout=report, stderr=log, timeout=120, check=True)
    session, = json.loads((out / (name + ".json")).read_text())["runtime"]["sessions"]
    assert session["engine"] == "rpg2k", session
    locations = [json.loads(l[l.index("{"):]) for l in (out / (name + ".log")).read_text().splitlines()
                 if "RPG Maker 2000/2003 frame" in l]
    image = Image.open(out / (name + ".png")).convert("RGB")
    assert image.size == (320, 240)
    return session["native"], locations, image


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("binary", type=Path)
    p.add_argument("make_fixture", type=Path)
    p.add_argument("output_parent", type=Path)
    a = p.parse_args()
    a.output_parent.mkdir(parents=True, exist_ok=True)
    out = Path(tempfile.mkdtemp(prefix="rpg2k-", dir=a.output_parent)).resolve()
    print(out, flush=True)
    subprocess.run([a.make_fixture.resolve(), out / "projects"], check=True, stdout=subprocess.DEVNULL)
    binary = a.binary.resolve()
    summary = {}
    for edition in (2000, 2003):
        project = out / "projects" / f"LanternRoad{edition}"
        res = out / str(edition)
        res.mkdir()
        data = res / "state"
        # Title.
        native, locs, img = run(binary, project, res, "title", 90, None, data)
        assert native["edition"] == edition and locs[-1]["scene"] == "title"
        assert img.getpixel((160, 90)) == (240, 220, 80), "title picture centre"
        # Dialogue, choice, menu, effects.
        t = Track()
        opening(t)
        t.press("escape", 60)
        t.press("escape", 60)
        t.walk("down", 4)
        t.walk("left", 2)
        t.walk("left", 1)
        t.press("enter", 0)
        effects = t.f + 110
        native, locs, img = run(binary, project, res, "effects", effects, t.dump(res / "effects.track"), data)
        assert any(l["scene"] == "menu" for l in locs)
        assert locs[-1]["gold"] == 100 and (locs[-1]["x"], locs[-1]["y"]) == (4, 10)
        r, g, b = img.getpixel((40, 60))
        assert b > r and b > 100, f"tinted screen {r, g, b}"
        # Teleport round trip, shop, inn and save to slot 1.
        t = Track()
        opening(t)
        t.walk("down", 1)
        t.walk("right", 11)
        t.walk("right", 1, 160)
        t.press("enter", 60)
        t.walk("left", 1, 200)
        t.walk("left", 4)
        t.walk("down", 3)
        t.walk("right", 1)
        t.press("enter", 80)
        for k in ["enter", "enter", "enter"]:
            t.press(k, 30)
        t.press("escape", 30)
        t.press("escape", 60)
        t.walk("up", 3)
        t.walk("left", 3)
        t.walk("up", 3)
        t.walk("up", 1)
        t.press("enter", 120)
        t.press("enter", 300)
        for k in ["escape", "down", "down", "down", "enter", "enter", "escape", "escape"]:
            t.press(k, 40)
        native, locs, img = run(binary, project, res, "town", t.f + 60, t.dump(res / "town.track"), data)
        maps = [l["map"] for l in locs]
        assert 2 in maps and maps[-1] == 1, maps
        golds = [l["gold"] for l in locs]
        assert 80 in golds and golds[-1] == 70, golds
        saves = list(data.rglob("Save01.lsd"))
        assert len(saves) == 1, saves
        # Fresh process: Continue loads slot 1.
        t = Track()
        t.press("enter", 40)
        t.press("enter", 80)
        native, locs, img = run(binary, project, res, "load", t.f + 40, t.dump(res / "load.track"), data)
        assert locs[-1]["scene"] == "map" and locs[-1]["gold"] == 70 and (locs[-1]["x"], locs[-1]["y"]) == (10, 4), locs[-1]
        # Battle against two slimes, won with repeated Enter.
        t = Track()
        opening(t)
        t.walk("down", 4)
        t.walk("down", 2)
        t.walk("right", 4)
        t.walk("right", 1)
        t.walk("right", 1, 40)
        for _ in range(200):
            t.press("enter", 15)
        native, locs, img = run(binary, project, res, "battle", t.f, t.dump(res / "battle.track"), res / "state-battle")
        assert any(l["scene"] == "battle" for l in locs)
        assert locs[-1]["scene"] == "map" and locs[-1]["gold"] == 130 and locs[-1]["battle"] is None, locs[-1]
        summary[edition] = {"frames": native["frames"], "missing_audio": native["missing_audio"]}
    (out / "summary.json").write_text(json.dumps(summary, indent=1))
    print(json.dumps(summary))


if __name__ == "__main__":
    main()
