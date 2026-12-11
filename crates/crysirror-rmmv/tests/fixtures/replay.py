# SPDX-License-Identifier: MPL-2.0
"""Build the authored "Harbor Lights" projects (RPG Maker MV and MZ), drive
the desktop player headless through scripted routes in fresh processes and
check captures and native save files.

    python3 -I replay.py <crysirror binary> <mv corescript> <mz corescript> <output dir>

Checks per edition: title capture; New Game -> menu -> Save writes the
NW.js save file (save/file1.rpgsave, save/file1.rmmzsave) into the client
save root; a new process continues from it to the same map capture; an
encrypted copy of the project (.rpgmvp / .png_ images) renders the title
identically; with FFmpeg present (a test-data tool only), the Play Movie
command on the title shows a synthetic 4:3 WebM letterboxed over the hidden
screen and the title returns unchanged when it ends. MV also checks the screen tint (a PIXI colour matrix filter
program) against the colour matrix arithmetic. With a local Effekseer
TestData checkout, MZ also checks Effekseer blending, a lit model drawn over
the window layer and a material file program.
"""
import json
import shutil
import subprocess
import sys
from pathlib import Path

from PIL import Image

HERE = Path(__file__).resolve().parent
KEY = bytes.fromhex("d41d8cd98f00b204e9800998ecf8427e")
HEADER = bytes.fromhex("5250474d560000000003010000000000")


def track(path, entries):
    path.write_text(json.dumps(entries))
    return path


def presses(keys, start=60):
    t, f = [], start
    for key, gap in keys:
        t.append({"frame": f, "pressed": [key]})
        f += gap
    return t


def run(binary, project, data, frames, capture, input_track=None):
    cmd = [binary, "play", str(project), "--headless", "--no-audio", "--data-dir", str(data), "--frames", str(frames), "--capture", str(capture)]
    if input_track:
        cmd += ["--input-track", str(input_track)]
    out = subprocess.run(cmd, capture_output=True, text=True, timeout=300)
    assert out.returncode == 0, out.stderr[-2000:]
    errors = [l for l in out.stderr.splitlines() if " ERROR " in l]
    assert not errors, errors
    return Image.open(capture).convert("RGB")


def encrypt(src, dst, mz):
    shutil.rmtree(dst, ignore_errors=True)
    shutil.copytree(src, dst)
    for p in (dst / "img").rglob("*.png"):
        # MV leaves the window skin plain (Decrypter._ignoreList) and loads
        # Loading.png without decryption.
        if not mz and p.parent.name == "system" and p.name in ("Window.png", "Loading.png"):
            continue
        data = p.read_bytes()
        body = bytes(b ^ KEY[i] for i, b in enumerate(data[:16])) + data[16:]
        (p.with_name(p.name + "_") if mz else p.with_suffix(".rpgmvp")).write_bytes(HEADER + body)
        p.unlink()
    system = dst / "data" / "System.json"
    s = json.loads(system.read_text())
    s.update({"hasEncryptedImages": True, "hasEncryptedAudio": True, "encryptionKey": KEY.hex()})
    system.write_text(json.dumps(s))


def tone_expected(base, tone):
    """MV Spriteset tone: reset, adjustTone, adjustSaturation (PIXI 4 colour matrix)."""
    def mul(a, b):
        out = []
        for row in range(4):
            for col in range(5):
                v = sum(a[row * 5 + k] * b[k * 5 + col] for k in range(4))
                out.append(v + a[row * 5 + 4] if col == 4 else v)
        return out

    def norm(m):
        m = list(m)
        for i in (4, 9, 14, 19):
            m[i] /= 255
        return m
    m = [1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0]
    r, g, b, gray = (v / 255 for v in tone)
    m = norm(mul(m, [1, 0, 0, r, 0, 0, 1, 0, g, 0, 0, 0, 1, b, 0, 0, 0, 0, 1, 0]))
    x = -gray * 2 / 3 + 1
    y = (x - 1) * -0.5
    m = norm(mul(m, [x, y, y, 0, 0, y, x, y, 0, 0, y, y, x, 0, 0, 0, 0, 0, 1, 0]))
    c = [v / 255 for v in base] + [1]
    return [max(0, min(1, sum(m[i * 5 + k] * c[k] for k in range(4)) + m[i * 5 + 4])) * 255 for i in range(3)]


def main():
    binary, mv_core, mz_core, out = sys.argv[1], Path(sys.argv[2]), Path(sys.argv[3]), Path(sys.argv[4])
    out.mkdir(parents=True, exist_ok=True)
    projects = {"mv": out / "mv", "mz": out / "mz"}
    subprocess.run([sys.executable, "-I", str(HERE / "make_mv.py"), str(mv_core), str(projects["mv"])], check=True, stdout=subprocess.DEVNULL)
    subprocess.run([sys.executable, "-I", str(HERE / "make_mz.py"), str(mv_core), str(mz_core), str(projects["mz"])], check=True, stdout=subprocess.DEVNULL)
    save = track(out / "save.json", presses([("enter", 150), ("escape", 60)] + [("down", 12)] * 6 + [("enter", 60), ("enter", 90), ("escape", 40), ("escape", 40)]))
    cont = track(out / "continue.json", presses([("enter", 60), ("enter", 60)]))
    for edition, project in projects.items():
        data = out / f"data-{edition}"
        shutil.rmtree(data, ignore_errors=True)
        title = run(binary, project, data, 300, out / f"{edition}-title.png")
        assert title.size == (816, 624), title.size
        run(binary, project, data, 700, out / f"{edition}-save.png", save)
        suffix = "rpgsave" if edition == "mv" else "rmmzsave"
        files = sorted(p.name for p in data.rglob(f"*.{suffix}"))
        assert files == [f"file1.{suffix}", f"global.{suffix}"], files
        assert all(p.parent.name == "save" for p in data.rglob(f"*.{suffix}"))
        continued = run(binary, project, data, 300, out / f"{edition}-continue.png", cont)
        fresh = run(binary, project, out / f"data-{edition}-fresh", 300, out / f"{edition}-new.png", cont)
        assert continued.tobytes() == fresh.tobytes(), "continued map differs from the saved position"
        encrypted = out / f"{edition}-encrypted"
        encrypt(project, encrypted, edition == "mz")
        enc_title = run(binary, encrypted, out / f"data-{edition}-enc", 300, out / f"{edition}-enc-title.png")
        assert enc_title.tobytes() == title.tobytes(), "encrypted title differs"
        print(f"{edition}: title, NW.js save/continue and encrypted images passed")

    # MV screen tint [-68, -68, 0, 68] over the grass (70, 150, 60): the last
    # frame before the flash is one interpolation step (29/30) short of it.
    t = [{"frame": 60, "pressed": ["enter"]}]
    f = 200
    for key, tiles in (("left", 3), ("down", 1)):
        t += [{"frame": f, "down": [key]}, {"frame": f + tiles * 16 - 2, "down": []}]
        f += tiles * 16 + 10
    t += [{"frame": f, "down": ["down"]}, {"frame": f + 4, "down": []}, {"frame": f + 12, "pressed": ["enter"]}]
    tint = run(binary, projects["mv"], out / "data-mv-tint", 355, out / "mv-tint.png", track(out / "tint.json", t))
    got = tint.getpixel((700, 550))
    want = tone_expected((70, 150, 60), [v * 29 / 30 for v in (-68, -68, 0, 68)])
    assert all(abs(a - b) <= 2 for a, b in zip(got, want)), (got, want)
    print(f"mv: screen tint program {got} matches colour matrix {[round(v, 1) for v in want]}")

    # PIXI.Graphics shapes added by a plugin on the MZ title: rasterized by
    # the shared Canvas 2D.
    shapes = out / "mz-graphics"
    shutil.rmtree(shapes, ignore_errors=True)
    shutil.copytree(projects["mz"], shapes)
    (shapes / "js" / "plugins.js").write_text("""var $plugins = [];
(function () {
    var start = Scene_Title.prototype.start;
    Scene_Title.prototype.start = function () {
        start.call(this);
        var g = new PIXI.Graphics();
        g.beginFill(0xff0000, 1); g.drawCircle(100, 100, 40); g.endFill();
        g.lineStyle(6, 0x00ff00, 1); g.moveTo(200, 60); g.lineTo(300, 140); g.lineTo(200, 140); g.closePath();
        g.lineStyle(0); g.beginFill(0xffff00); g.drawStar(560, 100, 5, 40); g.endFill();
        this.addChild(g);
    };
})();
""")
    image = run(binary, shapes, out / "data-mz-graphics", 200, out / "mz-graphics.png")
    for at, colour in (((100, 100), (255, 0, 0)), ((100, 62), (255, 0, 0)), ((200, 100), (0, 255, 0)), ((250, 140), (0, 255, 0)), ((560, 100), (255, 255, 0))):
        assert image.getpixel(at) == colour, (at, image.getpixel(at), colour)
    assert image.getpixel((100, 50)) != (255, 0, 0) and image.getpixel((220, 120)) != (0, 255, 0)
    print("mz: PIXI.Graphics circle, stroked path and star rasterized")

    for edition, project in projects.items():
        movie(binary, project, edition, out)
    effekseer(binary, projects["mz"], out)
    effekseer_lit(binary, projects["mz"], out)
    effekseer_material(binary, projects["mz"], out)


def movie(binary, project, edition, out):
    """Play Movie (event command 261) from the title: the core picks the
    .webm file (canPlayType), plays it in a <video> over the canvas and hides
    the canvas; a 4:3 picture letterboxed in the 816×624 screen leaves black
    bars. When it ends the canvas shows again: the title is unchanged."""
    ffmpeg = shutil.which("ffmpeg")
    if not ffmpeg:
        print(f"{edition}: movie check skipped (no FFmpeg to author the synthetic movie)")
        return
    game = out / f"{edition}-movie"
    shutil.rmtree(game, ignore_errors=True)
    shutil.copytree(project, game)
    (game / "movies").mkdir()
    subprocess.run([ffmpeg, "-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "color=c=red:s=320x240:r=30:d=3",
                    "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=44100:duration=3", "-c:v", "libvpx", "-b:v", "200k",
                    "-c:a", "vorbis", "-strict", "-2", "-ac", "2", "-shortest", str(game / "movies" / "fixture.webm")], check=True)
    (game / "js" / "plugins.js").write_text("""var $plugins = [];
(function () {
    var start = Scene_Title.prototype.start;
    Scene_Title.prototype.start = function () {
        start.call(this);
        var interpreter = new Game_Interpreter();
        interpreter._params = ['fixture'];
        interpreter.command261(['fixture']);
    };
})();
""")
    playing = run(binary, game, out / f"data-{edition}-movie", 150, out / f"{edition}-movie.png")
    r, g, b = playing.getpixel((408, 312))
    assert r > 200 and g < 40 and b < 40, ("picture", (r, g, b))
    # 320×240 in 816×624: 816×612 at y 6, so 6-pixel bars above and below.
    assert all(playing.getpixel((x, y)) == (0, 0, 0) for x in (10, 408, 800) for y in (0, 2, 621, 623)), "letterbox bars"
    assert playing.getpixel((408, 8))[0] > 200
    ended = run(binary, game, out / f"data-{edition}-movie-end", 600, out / f"{edition}-movie-end.png")
    base = run(binary, project, out / f"data-{edition}-movie-base", 600, out / f"{edition}-movie-base.png")
    assert ended.tobytes() == base.tobytes(), "title after the movie differs"
    print(f"{edition}: Play Movie letterboxed over the hidden screen; the title returns when it ends")


def animation_plugin(effect):
    return """var $plugins = [];
(function () {
    var start = Scene_Title.prototype.start;
    Scene_Title.prototype.start = function () {
        start.call(this);
        var target = new Sprite();
        target.x = 408; target.y = 300;
        this.addChild(target);
        var anim = { id: 1, displayType: 0, effectName: "%s", offsetX: 0, offsetY: 0, rotation: { x: 0, y: 0, z: 0 },
            scale: 100, speed: 100, soundTimings: [], flashTimings: [], alignBottom: false };
        var s = new Sprite_Animation();
        s.setup([target], anim, false, 0, null);
        this.addChild(s);
    };
})();
""" % effect


def effekseer_lit(binary, project, out):
    """A lit model effect (Effekseer TestData, local reference only) added
    after the title's window layer: drawn over the command window with the
    runtime's light (ambient 40/255 alone on faces turned away, plus the
    (1, 1, 1) direction's diffuse on lit faces)."""
    testdata = HERE.parents[3] / "local" / "reference" / "effekseer-testdata" / "Effects"
    if not testdata.is_dir():
        print("mz: lit Effekseer check skipped (no local Effekseer TestData checkout)")
        return
    game = out / "mz-effekseer-lit"
    shutil.rmtree(game, ignore_errors=True)
    shutil.copytree(project, game)
    (game / "effects").mkdir()
    (game / "Models").mkdir()
    shutil.copy(testdata / "15" / "Lighing_Parameters1.efkefc", game / "effects" / "Lit.efkefc")
    shutil.copy(testdata / "Models" / "Block.efkmodel", game / "Models" / "Block.efkmodel")
    (game / "js" / "plugins.js").write_text(animation_plugin("Lit"))
    base = run(binary, project, out / "data-mz-lit-base", 70, out / "mz-lit-base.png")
    image = run(binary, game, out / "data-mz-lit", 70, out / "mz-lit.png")
    w, h = base.size
    # The command window: rows of its white frame below the title.
    rows = [y for y in range(h // 2, h) if sum(base.getpixel((x, y)) == (255, 255, 255) for x in range(w)) > 200]
    assert rows, "no command window frame"
    changed = [(x, y) for y in range(h) for x in range(w) if image.getpixel((x, y)) != base.getpixel((x, y))]
    inside = [p for p in changed if rows[0] < p[1] < rows[-1]]
    assert inside, "the effect is not drawn over the window layer"
    colours = {image.getpixel(p) for p in changed}
    assert (40, 40, 40) in colours, "no ambient-only face"
    assert any(c[0] == c[1] == c[2] and 185 <= c[0] <= 190 for c in colours), "no face lit by the (1, 1, 1) light"
    print(f"mz: lit Effekseer model drawn over the command window ({len(inside)} pixels) with ambient and diffuse shading")


def effekseer_material(binary, project, out):
    """A material file effect (Effekseer TestData, local reference only)
    whose generated program emits the UV as colour: red, green and yellow
    regions of the UV square appear."""
    testdata = HERE.parents[3] / "local" / "reference" / "effekseer-testdata" / "Effects"
    if not testdata.is_dir():
        print("mz: Effekseer material check skipped (no local Effekseer TestData checkout)")
        return
    game = out / "mz-effekseer-material"
    shutil.rmtree(game, ignore_errors=True)
    shutil.copytree(project, game)
    for d in ("effects", "Models", "Materials"):
        (game / d).mkdir()
    shutil.copy(testdata / "15" / "Material_UV1.efkefc", game / "effects" / "Uv.efkefc")
    shutil.copy(testdata / "Models" / "Block.efkmodel", game / "Models" / "Block.efkmodel")
    shutil.copy(testdata / "Materials" / "UV1.efkmat", game / "Materials" / "UV1.efkmat")
    (game / "js" / "plugins.js").write_text(animation_plugin("Uv"))
    base = run(binary, project, out / "data-mz-mat-base", 70, out / "mz-mat-base.png")
    image = run(binary, game, out / "data-mz-mat", 70, out / "mz-mat.png")
    w, h = base.size
    changed = [image.getpixel((x, y)) for y in range(h) for x in range(w) if image.getpixel((x, y)) != base.getpixel((x, y))]
    count = lambda f: sum(1 for c in changed if f(c))
    yellow, green, red = count(lambda c: c[0] > 200 and c[1] > 200 and c[2] < 60), count(lambda c: c[0] < 60 and c[1] > 200 and c[2] < 60), count(lambda c: c[0] > 200 and c[1] < 60 and c[2] < 60)
    assert yellow and green and red, (yellow, green, red)
    print(f"mz: Effekseer material program drawn ({len(changed)} pixels; UV colours red {red}, green {green}, yellow {yellow})")


def effekseer(binary, project, out):
    """MZ Sprite_Animation playing an Effekseer effect on the title: the
    effect's five blend-mode sprites (Effekseer TestData, local reference
    only) drawn around the target."""
    testdata = HERE.parents[3] / "local" / "reference" / "effekseer-testdata" / "Effects"
    if not testdata.is_dir():
        print("mz: Effekseer check skipped (no local Effekseer TestData checkout)")
        return
    game = out / "mz-effekseer"
    shutil.rmtree(game, ignore_errors=True)
    shutil.copytree(project, game)
    (game / "effects").mkdir()
    (game / "Textures").mkdir()
    shutil.copy(testdata / "15" / "BasicRenderSettings_Blend.efkefc", game / "effects" / "Blend.efkefc")
    shutil.copy(testdata / "Textures" / "Particle03.png", game / "Textures" / "Particle03.png")
    (game / "js" / "plugins.js").write_text(animation_plugin("Blend"))
    base = run(binary, project, out / "data-mz-efk-base", 70, out / "mz-efk-base.png")
    image = run(binary, game, out / "data-mz-efk", 70, out / "mz-efk.png")
    changed = [(x, y) for y in range(200, 400) for x in range(200, 616) if image.getpixel((x, y)) != base.getpixel((x, y))]
    assert changed, "no effect pixels"
    xs, ys = [p[0] for p in changed], [p[1] for p in changed]
    assert min(xs) < 408 < max(xs) and min(ys) < 300 < max(ys), (min(xs), min(ys), max(xs), max(ys))
    pixels = [image.getpixel(p) for p in changed]
    # Mul (zero, source colour) blackens the texture's transparent corners;
    # Sub removes red from the blue background; Add brightens.
    assert any(sum(c) < 10 for c in pixels), "no multiplied black"
    bg = base.getpixel((560, 300))
    assert any(c[0] < bg[0] and c[2] == bg[2] for c in pixels), "no subtracted red"
    assert any(image.getpixel(p)[0] > base.getpixel(p)[0] + 80 for p in changed), "no added brightness"
    print(f"mz: Effekseer animation drawn around the target {min(xs), min(ys), max(xs), max(ys)} with Mul/Sub/Add blending")


main()
