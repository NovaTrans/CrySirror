# SPDX-License-Identifier: MPL-2.0
"""Build "Harbor Lights" as an RPG Maker MZ project: the authored MV project
(make_mv.py) with the MZ core scripts and libraries of a local MZ corescript
checkout, the MZ bootstrap (main.js) and the MZ System.json fields.

    python3 -I make_mz.py <mv corescript checkout> <mz corescript checkout> <output dir>
"""
import json
import shutil
import subprocess
import sys
from pathlib import Path


def main():
    mv, mz, out = Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve(), Path(sys.argv[3])
    subprocess.run([sys.executable, "-I", str(Path(__file__).with_name("make_mv.py")), str(mv), str(out)], check=True, stdout=subprocess.DEVNULL)
    js = out / "js"
    shutil.rmtree(js)
    (js / "libs").mkdir(parents=True)
    (js / "plugins").mkdir()
    for f in mz.glob("rmmz_*.js"):
        shutil.copy(f, js / f.name)
    shutil.copy(mz / "main.js", js / "main.js")
    for f in (mz / "libs").iterdir():
        shutil.copy(f, js / "libs" / f.name)
    (js / "plugins.js").write_text("var $plugins = [];\n")
    # MZ button sheet: 11 blocks of 48 px, normal and pressed rows.
    from PIL import Image, ImageDraw
    sheet = Image.new("RGBA", (528, 96), (0, 0, 0, 0))
    d = ImageDraw.Draw(sheet)
    for i in range(11):
        for row in range(2):
            d.rectangle([i * 48 + 2, row * 48 + 2, i * 48 + 45, row * 48 + 45], fill=(60, 90, 160, 220) if row == 0 else (90, 130, 210, 230))
    sheet.save(out / "img" / "system" / "ButtonSet.png")
    (out / "fonts" / "gamefont.css").unlink(missing_ok=True)
    (out / "index.html").write_text(
        '<!DOCTYPE html>\n<html>\n<head>\n<meta charset="UTF-8">\n<title>Harbor Lights</title>\n'
        '</head>\n<body style="background-color: black">\n'
        '<script type="text/javascript" src="js/main.js"></script>\n</body>\n</html>\n')
    (out / "package.json").write_text(json.dumps({"name": "harbor-lights", "main": "index.html", "window": {"title": "Harbor Lights", "width": 816, "height": 624}}))
    data = out / "data"
    system = json.loads((data / "System.json").read_text())
    system.update({
        "advanced": {"gameId": 12345678, "screenWidth": 816, "screenHeight": 624, "uiAreaWidth": 816, "uiAreaHeight": 624,
                     "numberFontFilename": "", "fallbackFonts": "Verdana, sans-serif", "fontSize": 26, "mainFontFilename": "",
                     "windowOpacity": 192, "screenScale": 1, "picturesUpperLimit": 100},
        "battleback1Name": "Grass", "battleback2Name": "Sky", "battleSystem": 0,
        "itemCategories": [True, True, True, True], "optAutosave": False, "optKeyItemsNumber": False, "optMessageSkip": True,
        "optSplashScreen": False, "tileSize": 48, "faceSize": 144, "iconSize": 32,
        "titleCommandWindow": {"background": 0, "offsetX": 0, "offsetY": 0},
        "title1Name": "Harbor", "title2Name": "",
    })
    system["terms"]["messages"].update({"autosave": "Autosave", "emerge": "%1 emerged!"})
    (data / "System.json").write_text(json.dumps(system))
    for name in ["Skills.json", "Items.json"]:
        rows = json.loads((data / name).read_text())
        for r in rows:
            if r:
                r.setdefault("messageType", 1)
        (data / name).write_text(json.dumps(rows))
    print(out)


main()
