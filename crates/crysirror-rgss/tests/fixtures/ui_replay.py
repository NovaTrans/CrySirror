# SPDX-License-Identifier: MPL-2.0
"""USER32 beyond windows and messages, GDI regions, DDEML and DirectInput
(win32_ui_probe.rb with native/ui.dll) in XP, VX and Ace: the shaped
and layered popups are checked in the captured frame."""
from pathlib import Path
import argparse
import json
import subprocess
from tempfile import TemporaryDirectory

from PIL import Image

HERE = Path(__file__).resolve().parent
EDITIONS = [("XP", "RGSS104E.dll", "rxdata"), ("VX", "RGSS202E.dll", "rvdata"), ("Ace", r"System\RGSS301.dll", "rvdata2")]
BG = (10, 200, 30)


def project(game, library, extension, script):
    data = game / "Data"
    data.mkdir(parents=True)
    (game / "Game.ini").write_text(f"[Game]\nLibrary={library}\nScripts=Data\\Scripts.{extension}\nTitle=USER32 probe\n")
    pack = 'File.binwrite(ARGV[0], Marshal.dump([[1,"USER32".b,Zlib.deflate(STDIN.read.b)]]))'
    subprocess.run(["ruby", "-rzlib", "-e", pack, data / f"Scripts.{extension}"], input=script, text=True, check=True)
    (game / "ui.dll").write_bytes((HERE / "native" / "ui.dll").read_bytes())


def linear(c):
    c /= 255
    return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4


def srgb(c):
    c = c * 12.92 if c <= 0.0031308 else 1.055 * c ** (1 / 2.4) - 0.055
    return round(c * 255)


def over(top, alpha, bottom=BG):
    """The renderer blends in linear light on its sRGB targets."""
    return tuple(srgb(linear(t) * alpha / 255 + linear(b) * (1 - alpha / 255)) for t, b in zip(top, bottom))


def near(a, b, tolerance=4):
    return all(abs(x - y) <= tolerance for x, y in zip(a, b))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("player", type=Path)
    args = parser.parse_args()
    player = args.player.resolve()
    script = (HERE / "win32_ui_probe.rb").read_text()
    with TemporaryDirectory() as root:
        for name, library, ext in EDITIONS:
            game = Path(root, name)
            project(game, library, ext, script)
            qa = game.with_name(name + "-qa")
            png = game.with_name(name + ".png")
            done = subprocess.run([player, "play", game, "--data-dir", qa, "--headless", "--no-audio", "--frames", "40",
                                   "--capture", png], stdout=subprocess.PIPE, timeout=120)
            report = json.loads(done.stdout)
            if done.returncode or report.get("error"):
                raise RuntimeError(f"{name}: {report.get('error')}")
            markers = list(qa.rglob("win32-result.txt"))
            assert len(markers) == 1 and markers[0].read_bytes() == b"passed", name
            with Image.open(png) as image:
                rgb = image.convert("RGB")
            px = {
                "region corner": rgb.getpixel((21, 251)),
                "region inside": rgb.getpixel((50, 280)),
                "alpha": rgb.getpixel((120, 270)),
                "key": rgb.getpixel((163, 253)),
                "key solid": rgb.getpixel((180, 270)),
                "per-pixel alpha": rgb.getpixel((240, 270)),
                "layered unset": rgb.getpixel((300, 270)),
            }
            want = {
                "region corner": BG,
                "region inside": (255, 0, 0),
                "alpha": over((0, 0, 255), 128),
                "key": BG,
                "key solid": (255, 255, 0),
                "per-pixel alpha": over((255, 0, 0), 128),
                "layered unset": BG,
            }
            bad = {k: (px[k], want[k]) for k in want if not near(px[k], want[k])}
            assert not bad, (name, bad)
            print(f"{name}: regions, layered windows, clipboard, menus, controls, MDI, display modes, DPI, desktops, raw input, DDEML, dialogs and DirectInput 7/8 passed", flush=True)


if __name__ == "__main__":
    main()
