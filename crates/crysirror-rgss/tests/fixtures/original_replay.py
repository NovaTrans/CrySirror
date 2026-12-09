# SPDX-License-Identifier: MPL-2.0
"""Exercise installed, unmodified projects through desktop play and private QA slots."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile


def keys(actions):
    events = {}
    for frame, button, duration in actions:
        events[frame] = [button]
        events[frame + duration] = []
    return [dict(frame=f, down=v, pressed=v) for f, v in sorted(events.items())]


def confirms(start, stop, step, duration):
    return [(f, "enter", duration) for f in range(start, stop, step)]


def route(edition):
    if edition == "XP":
        intro = confirms(480, 55000, 42, 8)
        intro += [(i, "shift", 7) for i in range(36020, 55000, 380)]
        save = [(56200, "down", 42), (56500, "escape", 12), (56720, "up", 12),
                (56810, "up", 12), (57000, "enter", 12), (57200, "enter", 12)]
        return 57700, intro + save, "Save1.rxdata", (2, 9, 74)
    if edition == "VX":
        intro = confirms(480, 21000, 60, 6)
        intro += [(i, "shift", 6) for i in range(3504, 18000, 300)]
        intro += confirms(21030, 49500, 55, 7)
        bed = [(50100, "left", 12), (50300, "enter", 10), (50700, "enter", 10),
               (51200, "enter", 10), (51500, "enter", 10), (51900, "enter", 10)]
        return 59800, intro + bed + confirms(52040, 59400, 140, 8), "Quest1.rvdata", (4, 18, 18)
    intro = confirms(480, 15400, 61, 7) + confirms(15550, 22800, 70, 8)
    crystal = [(24000, "left", 15), (24200, "up", 20), (24400, "up", 15),
               (24700, "enter", 10), (24900, "enter", 10)]
    return 25200, intro + crystal, "Save01.rvdata2", (19, 11, 5)


def battle_route(edition):
    if edition == "XP":
        return [(1400, "enter", 12), (1850, "enter", 12), (2420, "right", 12)] + confirms(3250, 18000, 53, 8)
    cave = [(2200,"enter",10),(4300,"enter",10),(5800,"right",12),(6040,"up",150)]
    # The cave introduction occupies the map scene while the interpreter
    # displays dialogue. Finish it before the first one-tile movement.
    cave += confirms(6600,9800,59,12)
    cave += [(10100+175*i,button,15) for i,button in enumerate(["up","up","left","up","up","up","up"])]
    return cave + confirms(11450,23000,73,12)


def run(binary, edition, project, output, battle):
    root = Path(tempfile.mkdtemp(prefix=edition+"-", dir=output))
    print(root, flush=True)
    def play(label, frames, actions):
        folder = root / label
        folder.mkdir()
        cmd = [str(binary), "play", str(project), "--headless", "--no-audio", "--frames", str(frames),
               "--capture", str(folder/"frame.png"), "--data-dir", str(root/"qa")]
        if actions:
            track = folder / "input.json"
            track.write_text(json.dumps(keys(actions)))
            cmd += ["--input-track", str(track)]
        env = dict(os.environ, RUST_LOG="crysirror_rgss=info")
        with (folder/"play.json").open("w") as report, (folder/"play.log").open("w") as log:
            subprocess.run(cmd, stdout=report, stderr=log, check=True, timeout=240, env=env)
        parsed = json.loads((folder/"play.json").read_text())
        assert parsed["runtime"]["frame"] == frames
        return parsed["runtime"]["sessions"][0]["native"], (folder/"play.log").read_text()

    title, _ = play("title", 2600, [])
    assert title["location"]["scene"] == "Scene_Title"
    if edition == "VX":
        assert title["fullscreen_toggles"] == 1
    frames, actions, slot, position = route(edition)
    _, log = play("save", frames, actions)
    assert 'Some("Scene_Map")' in log
    found, = (root/"qa").rglob(slot)
    assert found.read_bytes()[:2] == bytes((4, 8))
    if edition == "VX":
        assert found.with_name("Quest1_ss.png").read_bytes().startswith(b"\x89PNG")
        load = [(1500, "enter", 12), (3300, "enter", 12), (3700, "enter", 12),
                (4200, "down", 12), (5000, "enter", 8), (5350, "right", 36), (5500, "down", 42)]
    elif edition == "Ace":
        # DataManager scans the slot headers before the file windows accept
        # input. Allow the Ruby worker to finish on a cold, busy machine.
        load = [(2200, "enter", 12), (5000, "enter", 12), (6500, "right", 12)]
    else:
        load = [(1400, "enter", 12), (1850, "enter", 12), (2420, "right", 12)]
    result, log = play("reload", {"VX":5900, "Ace":7000, "XP":3200}[edition], load)
    m, x, y = position
    assert f'scene: Some("Scene_Map"), map: Some({m}), x: Some({x}), y: Some({y})' in log
    print(edition, slot, found.stat().st_size, position, result, flush=True)
    if battle and edition in ["XP", "Ace"]:
        actions = battle_route(edition)
        native, log = play("battle-return", 23000, actions)
        assert native["masked_transition_frames"] == (40 if edition=="XP" else 60)
        assert 'Some("Scene_Battle")' in log and native["location"]["scene"]=="Scene_Map"
        if edition=="XP":
            assert 'battle_phase: Some(5)' in log
        else:
            assert native["location"]["map"]==20 and native["location"]["party_gold"]>150
        print(edition, "battle result", native, flush=True)


if __name__ == "__main__":
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("binary", type=Path)
    args.add_argument("edition", choices=["XP","VX","Ace"])
    args.add_argument("project", type=Path)
    args.add_argument("output", type=Path)
    args.add_argument("--battle", action="store_true", help="also finish the XP or Ace first battle after loading the new slot")
    options = args.parse_args()
    options.output.mkdir(parents=True, exist_ok=True)
    run(options.binary.resolve(), options.edition, options.project.resolve(), options.output.resolve(), options.battle)
