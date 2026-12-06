# SPDX-License-Identifier: MPL-2.0
"""Exercise the RGSS music/effect transport against the production, muted mixer."""
import argparse
import json
import math
from pathlib import Path
import struct
import subprocess
import tempfile
import wave

HERE = Path(__file__).resolve().parent
EDITIONS = [("XP", "RGSS104E.dll", "rxdata"), ("VX", "RGSS202E.dll", "rvdata"),
            ("Ace", "RGSS301.dll", "rvdata2")]

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    root = Path(tempfile.mkdtemp(prefix="audio-", dir=args.output)).resolve()
    print(root, flush=True)
    for label, dll, ext in EDITIONS:
        p = root / label
        (p/"Data").mkdir(parents=True)
        (p/"Audio").mkdir()
        (p/"Game.ini").write_text(f"[Game]\nLibrary={dll}\nScripts=Data/Scripts.{ext}\nTitle=Music clock\n")
        for name, duration in [("Clock", 8), ("Effect", 1.5)]:
            with wave.open(str(p/"Audio"/(name+".wav")), "wb") as wav:
                rate = 22050
                wav.setparams((1, 2, rate, 0, "NONE", "not compressed"))
                wav.writeframes(b"".join(struct.pack("<h", round(6000*math.sin(i*440*math.tau/rate)))
                                         for i in range(round(duration*rate))))
        subprocess.run(["ruby", "-rzlib", "-e",
                        "File.binwrite(ARGV[0],Marshal.dump([[1,'Transport',Zlib.deflate(File.binread(ARGV[1]))]]))",
                        p/"Data"/("Scripts."+ext), HERE/"audio_transport.rb"], check=True)
        with (p/"result.json").open("w") as out, (p/"run.log").open("w") as log:
            subprocess.run([args.binary.resolve(), "play", p, "--no-audio", "--headless",
                            "--frames", "950", "--data-dir", p/"qa"], stdout=out, stderr=log, check=True)
        report = json.loads((p/"result.json").read_text())
        mixer = report["runtime"]["channel_audio"]
        assert mixer["peak"] > 0.01 and mixer["rejected"] == 0, (label, mixer)
        positions, = (p/"qa").rglob("Positions.dat")
        print(label, positions.read_text(), flush=True)

if __name__ == "__main__":
    main()
