# SPDX-License-Identifier: MPL-2.0
"""Drive all directional chords through desktop input and observe the game's Ruby API."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile


# Down, left, right, up occupy bits 0..3. The ordering below also tests
# two opposite keys, three-key chords, release and changing the primary.
KEYS = ("down", "left", "right", "up")
# (mask, dir4 after several updates, dir8)
STATES = [
    (0, 0, 0), (1, 2, 2), (3, 4, 1), (2, 4, 4), (10, 8, 7), (8, 8, 8),
    (12, 6, 9), (4, 6, 6), (5, 2, 3), (0, 0, 0), (6, 0, 0), (0, 0, 0),
    (9, 0, 0), (0, 0, 0), (7, 4, 1), (0, 0, 0), (11, 4, 1), (0, 0, 0),
    (13, 6, 3), (0, 0, 0), (14, 8, 7), (0, 0, 0), (15, 4, 1), (0, 0, 0),
]

SCRIPT = """
previous=nil
stable=0
loop do
  Graphics.update
  Input.update
  mask=0
  [2,4,6,8].each_with_index{|d,i|mask |= (1<<i) if Input.press?(d)}
  if mask!=previous
    previous=mask
    stable=0
  end
  stable+=1
  if stable==4
    File.open("Directions.txt","ab"){|f|f.write([mask,Input.dir4,Input.dir8].join(",")+"\\n")}
  end
end
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("output", type=Path)
    options = parser.parse_args()
    options.output.mkdir(parents=True, exist_ok=True)
    root = Path(tempfile.mkdtemp(prefix="directions-", dir=options.output)).resolve()
    print(root, flush=True)
    track = root / "input.json"
    events = []
    previous = 0
    for i, (mask, _, _) in enumerate(STATES[1:], 1):
        down = [k for bit, k in enumerate(KEYS) if mask & (1 << bit)]
        pulse = [k for bit, k in enumerate(KEYS) if mask & ~previous & (1 << bit)]
        events.append(dict(frame=120 + i*60, down=down, pressed=pulse))
        previous = mask
    track.write_text(json.dumps(events))
    for label, dll, ext in [("XP", "RGSS104E", "rxdata"), ("VX", "RGSS202E", "rvdata"),
                            ("Ace", "RGSS301", "rvdata2")]:
        project = root / label
        (project / "Data").mkdir(parents=True)
        scripts = f"Data/Scripts.{ext}"
        (project / "Game.ini").write_text(f"[Game]\nLibrary={dll}.dll\nScripts={scripts}\n")
        subprocess.run(["ruby", "-rzlib", "-e",
                        "File.binwrite(ARGV[0],Marshal.dump([[1,'Directions',Zlib.deflate(STDIN.read)]]))",
                        project / scripts], input=SCRIPT, text=True, check=True)
        with (project / "play.json").open("w") as out, (project / "play.log").open("w") as log:
            subprocess.run([options.binary.resolve(), "play", project, "--headless", "--no-audio",
                            "--frames", "1650", "--data-dir", project / "qa", "--input-track", track],
                           stdout=out, stderr=log, timeout=60, check=True)
        evidence, = (project / "qa").rglob("Directions.txt")
        observed = [tuple(map(int, row.split(","))) for row in evidence.read_text().splitlines()]
        assert observed == STATES, (label, observed)
        print(label, len(observed), "stable inputs;", len(set(m for m, _, _ in observed)), "distinct masks", flush=True)


if __name__ == "__main__":
    main()
