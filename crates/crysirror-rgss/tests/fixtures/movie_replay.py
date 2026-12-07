# SPDX-License-Identifier: MPL-2.0
"""Test Ace's blocking movie command, embedded PCM, native-size centering and return."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

from PIL import Image

def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("binary", type=Path)
    ap.add_argument("output", type=Path)
    ap.add_argument("--ffmpeg", default="ffmpeg", help="FFmpeg with libtheora and libvorbis encoders")
    args = ap.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    root = Path(tempfile.mkdtemp(prefix="movie-", dir=args.output)).resolve()
    print(root, flush=True)
    p = root/"Ace"
    (p/"Movies").mkdir(parents=True)
    (p/"Data").mkdir()
    (p/"Game.ini").write_text("[Game]\nLibrary=RGSS301.dll\nScripts=Data/Scripts.rvdata2\n")
    ruby = """s=Sprite.new
s.bitmap=Bitmap.new(Graphics.width, Graphics.height)
s.bitmap.fill_rect(s.bitmap.rect,Color.new(75,0,0))
4.times{Graphics.update}
before=Graphics.frame_count
Graphics.play_movie('Movies/Signal')
raise "advanced caller frame count during movie" unless Graphics.frame_count==before
s.bitmap.fill_rect(s.bitmap.rect,Color.new(23,147,59))
File.open("Returned.dat","wb"){|f|f.write("done")}
loop{Graphics.update}
"""
    subprocess.run(["ruby", "-rzlib", "-e",
                    "File.binwrite(ARGV[0],Marshal.dump([[1,'Movie',Zlib.deflate(STDIN.read)]]))",
                    p/"Data"/"Scripts.rvdata2"], input=ruby, text=True, check=True)
    subprocess.run([args.ffmpeg, "-loglevel", "error", "-f", "lavfi", "-i", "color=red:s=96x64:r=12:d=2",
                    "-f", "lavfi", "-i", "color=blue:s=96x64:r=12:d=2", "-f", "lavfi", "-i",
                    "sine=frequency=320:duration=5", "-filter_complex", "[0:v][1:v]concat=n=2:v=1:a=0[v]",
                    "-map","[v]", "-map","2:a", "-c:v","libtheora", "-c:a","libvorbis",
                    str(p/"Movies"/"Signal.ogv")],check=True)
    # Sample a single playback. Worker preparation time varies independently
    # of the game clock. Classify the actual output by color and order.
    env=dict(os.environ, CRYSIRROR_OFFSCREEN_PACING_MS="2", CRYSIRROR_HEADLESS_CAPTURE_EVERY="25")
    with (root/"play.json").open("w") as result, (root/"play.log").open("w") as log:
        subprocess.run([args.binary.resolve(), "play", p, "--headless", "--no-audio", "--frames", "440",
                        "--data-dir", root/"qa", "--capture", root/"frame.png"], stdout=result, stderr=log, env=env, check=True)
    states=[]
    starts=[]
    for capture in sorted(root.glob("frame-*.png")):
        with Image.open(capture) as image:
            rgb=image.convert("RGB")
        c=rgb.getpixel((272,208))
        if c==(75,0,0) or c==(0,0,0):
            assert not states
            continue
        if c==(23,147,59):
            state="return"
        else:
            assert rgb.getpixel((223,208))==(0,0,0) and rgb.getpixel((320,208))==(0,0,0)
            assert rgb.getpixel((224,208))==c and rgb.getpixel((319,208))==c
            if c[0]>225 and c[1]<25 and c[2]<25:
                state="red"
            elif c[2]>225 and c[0]<25 and c[1]<25:
                state="blue"
            else:
                raise AssertionError((capture,c))
        if not states or states[-1]!=state:
            states.append(state)
            starts.append(int(capture.stem.rsplit("-",1)[1]))
            print(state,capture.name,c,flush=True)
    assert states==["red","blue","return"],states
    # A fifth second of Vorbis follows the four-second picture sequence.
    assert 275 <= starts[2]-starts[0] <= 350, starts
    rt=json.loads((root/"play.json").read_text())["runtime"]
    assert rt["channel_audio"]["peak"]>0.005 and not rt["media"]["resources"]
    assert next((root/"qa").rglob("Returned.dat")).read_bytes()==b"done"

if __name__=="__main__":
    main()
