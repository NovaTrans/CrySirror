# SPDX-License-Identifier: MPL-2.0
"""Create three private QA projects, run desktop play in fresh processes and check the captures."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import time

from PIL import Image

HERE = Path(__file__).resolve().parent


def inventory(root):
    return {str(p.relative_to(root)): hashlib.sha256(p.read_bytes()).hexdigest()
            for p in root.rglob("*") if p.is_file()}


def capture(binary, project, path, phase, frames, track):
    command = [binary, "play", project, "--headless", "--no-audio", "--frames", str(frames),
               "--data-dir", path / "state", "--capture", path / (phase + ".png")]
    if track:
        command += ["--input-track", track]
    start = time.monotonic()
    with (path / (phase + ".json")).open("w") as report, (path / (phase + ".log")).open("w") as log:
        subprocess.run(command, stdout=report, stderr=log, timeout=60, check=True)
    elapsed = time.monotonic() - start
    data = json.loads((path / (phase + ".json")).read_text())
    rt = data["runtime"]
    assert rt["frame"] == frames
    session, = rt["sessions"]
    assert session["engine"] == "rgss" and session["native"]["graphics_frames"] > 0
    assert rt["channel_audio"]["peak"] > 0.01 and rt["channel_audio"]["rejected"] == 0
    with Image.open(path / (phase + ".png")) as image:
        rgb = image.convert("RGB")
    return rgb, session["native"], elapsed, rt["channel_audio"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("output_parent", type=Path)
    parser.add_argument("--mri18", type=Path)
    parser.add_argument("--mri19", type=Path)
    args = parser.parse_args()
    args.output_parent.mkdir(parents=True, exist_ok=True)
    out = Path(tempfile.mkdtemp(prefix="rgss-", dir=args.output_parent)).resolve()
    print(out, flush=True)
    projects = out / "projects"
    subprocess.run(["ruby", HERE / "make.rb", projects], check=True)
    subprocess.run(["ruby", HERE / "archive.rb", projects], check=True)
    before = inventory(projects)
    summary = {}
    for version, (label, extension) in enumerate([("XP", "rxdata"), ("VX", "rvdata"), ("Ace", "rvdata2")], 1):
        mri = args.mri19 if version == 3 else args.mri18
        oracle = HERE / ("mri-1.9.2.expected" if version == 3 else "mri-1.8.1.expected")
        if mri:
            ref = out / ("reference-" + label)
            ref.mkdir()
            subprocess.run([mri.resolve(), HERE / "ruby_profile.rb"], cwd=ref, check=True)
            assert (ref / "RubyProfile.txt").read_bytes() == oracle.read_bytes()
        loose_images = {}
        for suffix in ["", "-packed"]:
            name = label + suffix
            result = out / name
            result.mkdir()
            metrics = {}
            for phase, frames in [("title", 175), ("new", 350), ("load", 250)]:
                track = None if phase == "title" else projects / (phase + ".json")
                rgb, native, elapsed, audio = capture(args.binary.resolve(), projects / name, result, phase, frames, track)
                assert native["profile"] == version
                assert rgb.size == ((640, 480) if version == 1 else (544, 416))
                if phase == "title":
                    assert rgb.getpixel((48, 55)) == (173, 151, 91)
                    w, h = rgb.size
                    assert rgb.getpixel((w-68, h-70)) == (210, 176, 82)
                    assert rgb.getpixel((w-39, h-70)) == (37, 72, 66)
                    # The cursor tint is behind the text; changing the painter
                    # order leaves the title intact but darkens the New Game label.
                    label_pixels = rgb.crop((65, 133, 208, 179))
                    assert sum(count for count, color in label_pixels.getcolors(7000) if min(color) >= 245) > 10
                    # Fully bright text pixels inside the window contents.
                    assert sum(count for count, color in rgb.crop((65, 68, 340, 126)).getcolors(15000) if min(color) >= 245) > 60
                else:
                    assert rgb.getpixel((210, 181)) == (245, 208, 103)  # actor at the saved gate
                    # The red/green additive range marker lies over a normal
                    # ground tile. Its opacity advances in four-update steps.
                    normal = rgb.getpixel((178, 148))
                    marked = rgb.getpixel((242, 148))
                    assert normal == (55, 102, 70), normal
                    assert marked[0]>normal[0]+30 and marked[1]>normal[1] and marked[2]==normal[2], (normal,marked)
                    if version >= 2:
                        for coord, expected in [((304,222), (129,89,50)), ((304,237), (183,122,75)),
                                                ((304,244), (64,116,80))]:
                            assert rgb.getpixel(coord) == expected, (name, coord, rgb.getpixel(coord))
                    if version == 3:
                        for coord in [(77, 79), (96, 99)]:
                            assert rgb.getpixel(coord) == (44, 83, 56), (coord, rgb.getpixel(coord))
                        for coord in [(96, 79), (77, 99)]:
                            assert rgb.getpixel(coord) == (64, 116, 80)
                        assert rgb.getpixel((110, 80)) == (151, 79, 43)
                    assert rgb.getpixel((39, 76)) == (29, 61, 53)  # outside the viewport
                    assert rgb.getpixel((42, 94)) == (30, 115 if version == 1 else 85, 96)
                    assert rgb.getpixel((59, 94)) == (155 if version == 1 else 105, 55, 96)
                digest = hashlib.sha256(rgb.tobytes()).hexdigest()
                static = rgb.copy()
                if phase != "title":
                    # Input is sampled in host frames. Asset preparation can
                    # shift the floor marker's animation phase by one update.
                    # Its actual additive output was checked above.
                    static.paste((0,0,0), (232,138,264,170))
                static_digest=hashlib.sha256(static.tobytes()).hexdigest()
                if suffix:
                    assert loose_images[phase] == static_digest, (name, phase)
                else:
                    loose_images[phase] = static_digest
                metrics[phase] = dict(native, process_seconds=round(elapsed, 3),
                                      frame=frames, pixel_sha256=digest, mixer_peak=audio["peak"])
            save, = (result / "state").rglob("Save01." + extension)
            assert save.with_name("RubyProfile.txt").read_bytes() == oracle.read_bytes()
            if version < 3:
                # Payloads from executing the XP and VX help-file actor
                # definitions with a native-order 16-bit parameter table.
                digest = ["14796b080d54775ca500d0105e2474ec7e60deb39f7f6483a08618276bd0dcde",
                          "a31ac84fac5d14fbcca82fa2a2b17ce8ab96486cd998a4457e3c10ca69efd506"][version-1]
                raw = save.with_name("ActorParameters.bin").read_bytes()
                assert len(raw) == 1200 and hashlib.sha256(raw).hexdigest() == digest
            else:
                raw = save.with_name("ClassParameters.bin").read_bytes()
                assert len(raw) == 1600 and hashlib.sha256(raw).hexdigest() == "4c8dad722c1eee2c6d8d8147792853c16e0b905bb27b5f298547523ad663d1b5"
            subprocess.run([mri.resolve() if mri else "ruby", HERE / "check_slot.rb",
                            save, save.with_name("MarshalRoundtrip.dat")], check=True)
            metrics["slot_bytes"] = save.stat().st_size
            summary[name] = metrics
            print(name, metrics["title"]["first_visible_ms_from_adapter_creation"], "ms", flush=True)
    assert before == inventory(projects)
    (out / "measurements.json").write_text(json.dumps(summary, indent=2) + "\n")


if __name__ == "__main__":
    main()
