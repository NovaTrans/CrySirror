# SPDX-License-Identifier: MPL-2.0
"""DirectDraw/GDI presentation over the game window and streaming DirectSound
(win32_dx_probe.rb with native/dx.dll) in XP, VX and Ace."""
from pathlib import Path
import argparse
import json
import subprocess
from tempfile import TemporaryDirectory

from PIL import Image

HERE = Path(__file__).resolve().parent
EDITIONS = [("XP", "RGSS104E.dll", "rxdata"), ("VX", "RGSS202E.dll", "rvdata"), ("Ace", r"System\RGSS301.dll", "rvdata2")]


def project(game, library, extension, script):
    data = game / "Data"
    data.mkdir(parents=True)
    (game / "Game.ini").write_text(f"[Game]\nLibrary={library}\nScripts=Data\\Scripts.{extension}\nTitle=DirectX probe\n")
    pack = 'File.binwrite(ARGV[0], Marshal.dump([[1,"DirectX".b,Zlib.deflate(STDIN.read.b)]]))'
    subprocess.run(["ruby", "-rzlib", "-e", pack, data / f"Scripts.{extension}"], input=script, text=True, check=True)
    (game / "dx.dll").write_bytes((HERE / "native" / "dx.dll").read_bytes())


def sine_wav(path):
    """Three seconds of a 440 Hz sine at half scale, 44.1 kHz stereo 16-bit."""
    import math
    import wave
    with wave.open(str(path), "wb") as w:
        w.setnchannels(2)
        w.setsampwidth(2)
        w.setframerate(44100)
        frames = bytearray()
        for i in range(44100 * 3):
            v = int(16383 * math.sin(2 * math.pi * 440 * i / 44100))
            frames += v.to_bytes(2, "little", signed=True) * 2
        w.writeframes(bytes(frames))


def run(player, game, frames, extra=()):
    qa = game.with_name(game.name + "-qa")
    png = game.with_name(game.name + ".png")
    done = subprocess.run([player, "play", game, "--data-dir", qa, "--headless", "--no-audio", "--frames", str(frames),
                           "--capture", png, *extra], stdout=subprocess.PIPE, timeout=120)
    report = json.loads(done.stdout)
    if done.returncode or report.get("error"):
        raise RuntimeError(f"{game.name}: {report.get('error')}")
    markers = list(qa.rglob("win32-result.txt"))
    assert len(markers) == 1 and markers[0].read_bytes() == b"passed", game.name
    with Image.open(png) as image:
        return report["runtime"], image.convert("RGB")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("player", type=Path)
    args = parser.parse_args()
    player = args.player.resolve()
    script = (HERE / "win32_dx_probe.rb").read_text()
    with TemporaryDirectory() as root:
        for name, library, ext in EDITIONS:
            game = Path(root, name + "-windowed")
            project(game, library, ext, script.replace("DX_MODE", "windowed"))
            wav = Path(root, "capture.wav")
            if not wav.exists():
                sine_wav(wav)
            rt, rgb = run(player, game, 300, ["--audio-capture-file", wav])
            points = {"blt": (40, 30), "lock": (40, 60), "gdi": (110, 30), "rgss": (300, 200),
                      "popup over gdi": (150, 40), "popup": (170, 55), "popup below": (220, 120),
                      "overlay on key": (210, 215), "overlay off key": (250, 215)}
            px = {k: rgb.getpixel(p) for k, p in points.items()}
            want = {"blt": (255, 0, 0), "lock": (0, 0, 255), "gdi": (255, 255, 0), "rgss": (10, 200, 30),
                    "popup over gdi": (255, 0, 255), "popup": (255, 0, 255), "popup below": (10, 200, 30),
                    "overlay on key": (255, 0, 0), "overlay off key": (10, 200, 30)}
            assert px == want, (name, px)
            audio = rt["channel_audio"]
            assert audio["peak"] > 0.01 and audio["rejected"] == 0, (name, audio)
            print(f"{name}: windowed primary, overlay, window z-order, window DC, streaming, 3D, notification and capture passed (peak {audio['peak']:.3f})", flush=True)
            game = Path(root, name + "-fullscreen")
            project(game, library, ext, script.replace("DX_MODE", "fullscreen"))
            rt, rgb = run(player, game, 120)
            session, = rt["sessions"]
            frames = session["native"]["graphics_frames"]
            r, g, b = rgb.getpixel((rgb.width // 2, rgb.height // 2))
            assert (r, g) == (255, 0) and b in (254, 255), (name, (r, g, b))
            assert frames > 60, (name, frames)
            print(f"{name}: exclusive flip loop presented {frames} frames without returning", flush=True)
            game = Path(root, name + "-palette")
            project(game, library, ext, script.replace("DX_MODE", "palette"))
            rt, rgb = run(player, game, 120)
            px = rgb.getpixel((rgb.width // 2, rgb.height // 2))
            assert px == (255, 128, 0), (name, px)
            print(f"{name}: 8-bit primary follows its palette", flush=True)


if __name__ == "__main__":
    main()
