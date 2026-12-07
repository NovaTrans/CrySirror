# SPDX-License-Identifier: MPL-2.0
"""Build "Harbor Lights", an authored RPG Maker MV project, from the MIT
corescript (rpgtkoolmv/corescript) and procedurally drawn images.

    python3 -I make_mv.py <corescript checkout> <output dir>
"""
import json
import sys
from pathlib import Path

from PIL import Image, ImageDraw


def concat(core, group):
    files = json.loads((core / f"{group}.json").read_text())
    return "\n".join((core / f).read_text() for f in files)


def png(path, size, draw):
    path.parent.mkdir(parents=True, exist_ok=True)
    im = Image.new("RGBA", size, (0, 0, 0, 0))
    draw(ImageDraw.Draw(im), im)
    im.save(path)


def window_skin(d, im):
    # Background (0,0,96,96), pattern (0,96), frame (96,0,96,96), cursor (96,96,48,48), colours (96,144).
    d.rectangle([0, 0, 95, 95], fill=(30, 40, 110, 255))
    d.rectangle([0, 96, 95, 191], fill=(60, 60, 140, 80))
    d.rectangle([96, 0, 191, 95], outline=(255, 255, 255, 255), width=3)
    d.rectangle([96, 96, 143, 143], fill=(255, 255, 255, 90), outline=(255, 255, 255, 220))
    colors = [(255, 255, 255), (32, 160, 214), (255, 120, 76), (102, 204, 64), (153, 204, 255), (204, 192, 255), (255, 255, 160), (128, 128, 128),
              (192, 192, 192), (32, 112, 204), (255, 56, 16), (0, 160, 16), (62, 154, 222), (160, 152, 255), (255, 204, 32), (0, 0, 0),
              (132, 170, 255), (255, 255, 64), (255, 32, 32), (32, 32, 64), (224, 128, 64), (240, 192, 64), (64, 128, 192), (64, 192, 240),
              (128, 255, 128), (192, 128, 128), (128, 128, 255), (255, 128, 255), (0, 160, 64), (0, 224, 96), (160, 96, 224), (192, 128, 255)]
    for i, c in enumerate(colors):
        x, y = 96 + (i % 8) * 12, 144 + (i // 8) * 12
        d.rectangle([x, y, x + 11, y + 11], fill=c + (255,))


def character(d, im):
    # 4x2 characters of 3x4 frames, 48x48 each (576x384).
    bodies = [(200, 60, 60), (60, 120, 220), (200, 160, 40), (80, 180, 90), (150, 80, 200), (230, 120, 40), (90, 90, 90), (220, 220, 220)]
    for idx in range(8):
        bx, by = (idx % 4) * 144, (idx // 4) * 192
        for dirn in range(4):
            for f in range(3):
                x, y = bx + f * 48, by + dirn * 48
                d.ellipse([x + 16, y + 6, x + 32, y + 22], fill=(250, 210, 170, 255))
                d.rectangle([x + 14, y + 22, x + 34, y + 38], fill=bodies[idx] + (255,))
                d.rectangle([x + 16 + (f - 1) * 2, y + 38, x + 22 + (f - 1) * 2, y + 46], fill=(40, 40, 40, 255))
                d.rectangle([x + 26 - (f - 1) * 2, y + 38, x + 32 - (f - 1) * 2, y + 46], fill=(40, 40, 40, 255))


def tileset_a(d, im):
    # A1-style plain fill is not needed: the map uses B tiles only.
    d.rectangle([0, 0, im.width - 1, im.height - 1], fill=(70, 150, 60, 255))


def tileset_b(d, im):
    # 16x16 cells of 48px: 0 empty, 1 tree, 2 rock, 3 sign.
    d.rectangle([48 + 12, 6, 48 + 36, 34], fill=(30, 110, 40, 255))
    d.rectangle([48 + 20, 30, 48 + 28, 46], fill=(110, 70, 30, 255))
    d.ellipse([96 + 6, 14, 96 + 42, 44], fill=(120, 120, 130, 255))
    d.rectangle([144 + 18, 10, 144 + 30, 46], fill=(150, 100, 50, 255))


def main():
    core = Path(sys.argv[1]).resolve()
    out = Path(sys.argv[2])
    js = out / "js"
    (js / "libs").mkdir(parents=True, exist_ok=True)
    for group in ["rpg_core", "rpg_managers", "rpg_objects", "rpg_scenes", "rpg_sprites", "rpg_windows"]:
        (js / f"{group}.js").write_text(concat(core, group))
    for lib in ["lz-string.js", "pixi.js", "pixi-tilemap.js", "pixi-picture.js", "fpsmeter.js", "iphone-inline-video.browser.js"]:
        (js / "libs" / lib).write_text((core / "js" / "libs" / lib).read_text())
    (js / "main.js").write_text((core / "js" / "main.js").read_text())
    (js / "plugins.js").write_text("var $plugins = [];\n")
    (js / "plugins").mkdir(exist_ok=True)
    (out / "index.html").write_text((core / "template" / "index.html").read_text())
    (out / "fonts").mkdir(exist_ok=True)
    (out / "fonts" / "gamefont.css").write_text((core / "template" / "fonts" / "gamefont.css").read_text())

    img = out / "img"
    png(img / "system/Window.png", (192, 192), window_skin)
    png(img / "system/IconSet.png", (512, 512), lambda d, im: d.rectangle([32, 0, 63, 31], fill=(255, 0, 0, 255)))
    for name, size in [("Balloon", (480, 480)), ("Shadow1", (48, 48)), ("Shadow2", (48, 48)), ("Damage", (120, 400)), ("States", (96, 96)),
                       ("Weapons1", (576, 192)), ("Weapons2", (576, 192)), ("Weapons3", (576, 192)), ("ButtonSet", (480, 48)), ("GameOver", (816, 624)), ("Loading", (408, 48))]:
        png(img / f"system/{name}.png", size, lambda d, im: None)
    png(img / "system/Shadow1.png", (48, 48), lambda d, im: d.ellipse([10, 30, 38, 44], fill=(0, 0, 0, 90)))
    png(img / "system/Damage.png", (120, 400), lambda d, im: [d.text((i * 12 + 2, 2), str(i), fill=(255, 255, 255, 255)) for i in range(10)])
    png(img / "titles1/Harbor.png", (816, 624), lambda d, im: (d.rectangle([0, 0, 815, 623], fill=(20, 30, 80, 255)), d.ellipse([348, 120, 468, 240], fill=(250, 230, 120, 255)), d.rectangle([0, 470, 815, 623], fill=(20, 70, 120, 255))))
    png(img / "characters/People.png", (576, 384), character)
    png(img / "faces/People.png", (576, 288), lambda d, im: [d.ellipse([i * 144 + 30, 20, i * 144 + 114, 124], fill=(250, 210, 170, 255)) for i in range(4)])
    png(img / "tilesets/Field_A2.png", (768, 576), tileset_a)
    png(img / "tilesets/Field_B.png", (768, 768), tileset_b)
    png(img / "parallaxes/Sea.png", (816, 624), lambda d, im: d.rectangle([0, 0, 815, 623], fill=(30, 80, 150, 255)))
    png(img / "battlebacks1/Grass.png", (1000, 740), lambda d, im: d.rectangle([0, 0, 999, 739], fill=(70, 140, 70, 255)))
    png(img / "battlebacks2/Sky.png", (1000, 740), lambda d, im: d.rectangle([0, 0, 999, 300], fill=(120, 170, 240, 255)))
    png(img / "enemies/Crab.png", (120, 90), lambda d, im: d.ellipse([10, 20, 110, 85], fill=(220, 80, 50, 255)))
    png(img / "animations/Hit.png", (960, 192), lambda d, im: [d.ellipse([i * 192 + 96 - 20 * (i + 1), 96 - 20 * (i + 1), i * 192 + 96 + 20 * (i + 1), 96 + 20 * (i + 1)], outline=(255, 255, 120, 255), width=6) for i in range(5)])
    png(img / "pictures/Lamp.png", (64, 64), lambda d, im: d.ellipse([4, 4, 60, 60], fill=(255, 220, 120, 255)))

    data = out / "data"
    data.mkdir(exist_ok=True)
    w = lambda name, obj: (data / name).write_text(json.dumps(obj))
    sound = {"name": "", "pan": 0, "pitch": 100, "volume": 90}
    terms = {
        "basic": ["Level", "Lv", "HP", "HP", "MP", "MP", "TP", "TP", "EXP", "EXP"],
        "commands": ["Fight", "Escape", "Attack", "Guard", "Item", "Skill", "Equip", "Status", "Formation", "Save", "Game End", "Options", "Weapon", "Armor", "Key Item", "Equip", "Optimize", "Clear", "New Game", "Continue", None, "To Title", "Cancel", None, "Buy", "Sell"],
        "params": ["Max HP", "Max MP", "Attack", "Defense", "M.Attack", "M.Defense", "Agility", "Luck", "Hit", "Evasion"],
        "messages": {"actionFailure": "There was no effect on %1!", "actorDamage": "%1 took %2 damage!", "actorDrain": "%1 was drained of %2 %3!", "actorGain": "%1 gained %2 %3!", "actorLoss": "%1 lost %2 %3!", "actorNoDamage": "%1 took no damage!", "actorNoHit": "Miss! %1 took no damage!", "actorRecovery": "%1 recovered %2 %3!", "alwaysDash": "Always Dash", "bgmVolume": "BGM Volume", "bgsVolume": "BGS Volume", "buffAdd": "%1's %2 went up!", "buffRemove": "%1's %2 returned to normal!", "commandRemember": "Command Remember", "counterAttack": "%1 counterattacked!", "criticalToActor": "A painful blow!!", "criticalToEnemy": "An excellent hit!!", "debuffAdd": "%1's %2 went down!", "defeat": "%1 was defeated.", "emerge": "%1 emerged!", "enemyDamage": "%1 took %2 damage!", "enemyDrain": "%1 was drained of %2 %3!", "enemyGain": "%1 gained %2 %3!", "enemyLoss": "%1 lost %2 %3!", "enemyNoDamage": "%1 took no damage!", "enemyNoHit": "Miss! %1 took no damage!", "enemyRecovery": "%1 recovered %2 %3!", "escapeFailure": "However, it was unable to escape!", "escapeStart": "%1 has started to escape!", "evasion": "%1 evaded the attack!", "expNext": "To Next %1", "expTotal": "Current %1", "file": "File", "levelUp": "%1 is now %2 %3!", "loadMessage": "Load which file?", "magicEvasion": "%1 nullified the magic!", "magicReflection": "%1 reflected the magic!", "meVolume": "ME Volume", "obtainExp": "%1 %2 received!", "obtainGold": "%1\\G found!", "obtainItem": "%1 found!", "obtainSkill": "%1 learned!", "partyName": "%1's Party", "possession": "Possession", "preemptive": "%1 got the upper hand!", "saveMessage": "Save to which file?", "seVolume": "SE Volume", "substitute": "%1 protected %2!", "surprise": "%1 was surprised!", "useItem": "%1 uses %2!", "victory": "%1 was victorious!"},
    }
    w("System.json", {
        "airship": {"bgm": {"name": "", "pan": 0, "pitch": 100, "volume": 90}, "characterIndex": 3, "characterName": "People", "startMapId": 0, "startX": 0, "startY": 0},
        "armorTypes": ["", "General Armor"], "attackMotions": [{"type": 0, "weaponImageId": 0}],
        "battleBgm": {"name": "", "pan": 0, "pitch": 100, "volume": 90}, "battleback1Name": "Grass", "battleback2Name": "Sky", "battlerHue": 0, "battlerName": "",
        "boat": {"bgm": {"name": "", "pan": 0, "pitch": 100, "volume": 90}, "characterIndex": 0, "characterName": "People", "startMapId": 0, "startX": 0, "startY": 0},
        "currencyUnit": "G", "defeatMe": {"name": "", "pan": 0, "pitch": 100, "volume": 90}, "editMapId": 1, "elements": ["", "Physical"], "equipTypes": ["", "Weapon", "Shield", "Head", "Body", "Accessory"],
        "gameTitle": "Harbor Lights", "gameoverMe": {"name": "", "pan": 0, "pitch": 100, "volume": 90}, "locale": "en_US", "magicSkills": [1], "menuCommands": [True, True, True, True, True, True],
        "optDisplayTp": True, "optDrawTitle": True, "optExtraExp": False, "optFloorDeath": False, "optFollowers": True, "optSideView": False, "optSlipDeath": False, "optTransparent": False,
        "partyMembers": [1, 2], "ship": {"bgm": {"name": "", "pan": 0, "pitch": 100, "volume": 90}, "characterIndex": 1, "characterName": "People", "startMapId": 0, "startX": 0, "startY": 0},
        "skillTypes": ["", "Magic"], "sounds": [dict(sound) for _ in range(24)], "startMapId": 1, "startX": 6, "startY": 6,
        "switches": ["", "Talked", "Fought"] + [""] * 8, "terms": terms, "testBattlers": [], "testTroopId": 1, "title1Name": "Harbor", "title2Name": "",
        "titleBgm": {"name": "", "pan": 0, "pitch": 100, "volume": 90}, "variables": ["", "Count"] + [""] * 8, "versionId": 1, "victoryMe": {"name": "", "pan": 0, "pitch": 100, "volume": 90},
        "weaponTypes": ["", "Staff"], "windowTone": [0, 0, 0, 0],
    })
    params = [[300 + i * 30 for i in range(100)], [50 + i * 5 for i in range(100)]] + [[20 + i * 2 for i in range(100)] for _ in range(6)]
    w("Actors.json", [None] + [{"id": i, "battlerName": "", "characterIndex": i - 1, "characterName": "People", "classId": 1, "equips": [1, 0, 0, 0, 0], "faceIndex": i - 1, "faceName": "People", "traits": [], "initialLevel": 1, "maxLevel": 99, "name": n, "nickname": "", "note": "", "profile": ""} for i, n in [(1, "Mira"), (2, "Jun")]])
    w("Classes.json", [None, {"id": 1, "expParams": [30, 20, 30, 30], "traits": [{"code": 23, "dataId": 0, "value": 1}, {"code": 22, "dataId": 0, "value": 0.95}, {"code": 22, "dataId": 1, "value": 0.05}, {"code": 51, "dataId": 1, "value": 0}], "learnings": [{"level": 1, "note": "", "skillId": 3}], "name": "Sailor", "note": "", "params": params}])
    skill = lambda i, n, scope, dtype, formula, mp: {"id": i, "animationId": 1 if i != 2 else 0, "damage": {"critical": False, "elementId": -1, "formula": formula, "type": dtype, "variance": 20}, "description": "", "effects": [], "hitType": 1 if i == 1 else 0, "iconIndex": 64, "message1": " attacks!" if i == 1 else " casts %1!", "message2": "", "mpCost": mp, "name": n, "note": "", "occasion": 0 if i != 3 else 0, "repeats": 1, "requiredWtypeId1": 0, "requiredWtypeId2": 0, "scope": scope, "speed": 0, "stypeId": 0 if i < 3 else 1, "successRate": 100, "swingAnimation": False, "tpCost": 0, "tpGain": 10}
    w("Skills.json", [None, skill(1, "Attack", 1, 1, "a.atk * 4 - b.def * 2", 0), skill(2, "Guard", 11, 0, "0", 0), skill(3, "Heal", 7, 3, "200", 5)])
    w("Items.json", [None, {"id": 1, "animationId": 0, "consumable": True, "damage": {"critical": False, "elementId": 0, "formula": "0", "type": 0, "variance": 20}, "description": "Restores 500 HP.", "effects": [{"code": 11, "dataId": 0, "value1": 0, "value2": 500}], "hitType": 0, "iconIndex": 176, "itypeId": 1, "name": "Potion", "note": "", "occasion": 0, "price": 50, "repeats": 1, "scope": 7, "speed": 0, "successRate": 100, "tpGain": 0}])
    w("Weapons.json", [None, {"id": 1, "animationId": 1, "description": "", "etypeId": 1, "traits": [{"code": 31, "dataId": 1, "value": 0}, {"code": 22, "dataId": 0, "value": 0}], "iconIndex": 97, "name": "Oar", "note": "", "params": [0, 0, 10, 0, 0, 0, 0, 0], "price": 100, "wtypeId": 1}])
    w("Armors.json", [None])
    w("Enemies.json", [None, {"id": 1, "actions": [{"conditionParam1": 0, "conditionParam2": 0, "conditionType": 0, "rating": 5, "skillId": 1}], "battlerHue": 0, "battlerName": "Crab", "dropItems": [{"dataId": 1, "denominator": 1, "kind": 1}, {"dataId": 1, "denominator": 1, "kind": 0}, {"dataId": 1, "denominator": 1, "kind": 0}], "exp": 30, "traits": [{"code": 22, "dataId": 0, "value": 0.95}, {"code": 22, "dataId": 1, "value": 0.05}, {"code": 31, "dataId": 1, "value": 0}], "gold": 40, "name": "Crab", "note": "", "params": [120, 0, 30, 20, 10, 10, 10, 10]}])
    w("Troops.json", [None, {"id": 1, "members": [{"enemyId": 1, "x": 336, "y": 300, "hidden": False}, {"enemyId": 1, "x": 480, "y": 300, "hidden": False}], "name": "Crabs", "pages": [{"conditions": {"actorHp": 50, "actorId": 1, "actorValid": False, "enemyHp": 50, "enemyIndex": 0, "enemyValid": False, "switchId": 1, "switchValid": False, "turnA": 0, "turnB": 0, "turnEnding": False, "turnValid": False}, "list": [{"code": 0, "indent": 0, "parameters": []}], "span": 0}]}])
    w("States.json", [None, {"id": 1, "autoRemovalTiming": 0, "chanceByDamage": 100, "iconIndex": 1, "maxTurns": 1, "message1": " has fallen!", "message2": " is slain!", "message3": "", "message4": " revives!", "minTurns": 1, "motion": 3, "name": "Knockout", "note": "", "overlay": 0, "priority": 100, "releaseByDamage": False, "removeAtBattleEnd": False, "removeByDamage": False, "removeByRestriction": False, "removeByWalking": False, "restriction": 4, "stepsToRemove": 100, "traits": [{"code": 23, "dataId": 9, "value": 0}]}])
    w("Animations.json", [None, {"id": 1, "animation1Hue": 0, "animation1Name": "Hit", "animation2Hue": 0, "animation2Name": "", "frames": [[[i, 0, 0, 100, 0, 0, 255, 1]] for i in range(5)], "name": "Hit", "position": 1, "timings": []}])
    flags = [0] * 8192
    flags[0] = 16
    flags[1] = 15
    flags[2] = 15
    flags[3] = 15
    w("Tilesets.json", [None, {"id": 1, "flags": flags, "mode": 1, "name": "Field", "note": "", "tilesetNames": ["", "Field_A2", "", "", "", "Field_B", "", "", ""]}])
    w("CommonEvents.json", [None])
    w("MapInfos.json", [None, {"id": 1, "expanded": False, "name": "Pier", "order": 1, "parentId": 0, "scrollX": 0, "scrollY": 0}])
    width, height = 20, 15
    layers = [0] * (width * height * 6)
    for y in range(height):
        for x in range(width):
            layers[y * width + x] = 2816 + 0 * 48 + 47  # A2 autotile, full centre variant
    for (x, y) in [(3, 3), (15, 4), (4, 11)]:
        layers[2 * width * height + y * width + x] = 1  # tree (B)
    ev = lambda i, x, y, img, idx, trig, lst: {"id": i, "name": f"EV{i:03}", "note": "", "pages": [{"conditions": {"actorId": 1, "actorValid": False, "itemId": 1, "itemValid": False, "selfSwitchCh": "A", "selfSwitchValid": False, "switch1Id": 1, "switch1Valid": False, "switch2Id": 1, "switch2Valid": False, "variableId": 1, "variableValid": False, "variableValue": 0}, "directionFix": False, "image": {"tileId": 0, "characterName": img, "direction": 2, "pattern": 1, "characterIndex": idx}, "list": lst + [{"code": 0, "indent": 0, "parameters": []}], "moveFrequency": 3, "moveRoute": {"list": [{"code": 0, "parameters": []}], "repeat": True, "skippable": False, "wait": False}, "moveSpeed": 3, "moveType": 0, "priorityType": 1, "stepAnime": False, "through": False, "trigger": trig, "walkAnime": True}], "x": x, "y": y}
    talk = [
        {"code": 101, "indent": 0, "parameters": ["People", 2, 0, 2]},
        {"code": 401, "indent": 0, "parameters": ["Welcome to the harbor, \\N[1]."]},
        {"code": 401, "indent": 0, "parameters": ["Take this potion for the road."]},
        {"code": 126, "indent": 0, "parameters": [1, 0, 0, 2]},
        {"code": 121, "indent": 0, "parameters": [1, 1, 0]},
        {"code": 122, "indent": 0, "parameters": [1, 1, 0, 0, 7]},
        {"code": 125, "indent": 0, "parameters": [0, 0, 100]},
    ]
    fight = [
        {"code": 301, "indent": 0, "parameters": [0, 1, True, False]},
        {"code": 601, "indent": 0, "parameters": []},
        {"code": 121, "indent": 1, "parameters": [2, 2, 0]},
        {"code": 0, "indent": 1, "parameters": []},
        {"code": 602, "indent": 0, "parameters": []},
        {"code": 0, "indent": 1, "parameters": []},
        {"code": 604, "indent": 0, "parameters": []},
    ]
    effects = [
        {"code": 231, "indent": 0, "parameters": [1, "Lamp", 0, 0, 600, 100, 100, 100, 255, 0]},
        {"code": 232, "indent": 0, "parameters": [1, 0, 0, 0, 500, 160, 150, 150, 255, 0, 30, True]},
        {"code": 223, "indent": 0, "parameters": [[-68, -68, 0, 68], 30, True]},
        {"code": 224, "indent": 0, "parameters": [[255, 255, 255, 170], 20, True]},
        {"code": 223, "indent": 0, "parameters": [[0, 0, 0, 0], 20, True]},
        {"code": 122, "indent": 0, "parameters": [1, 1, 1, 0, 1]},
    ]
    events = [None, ev(1, 6, 4, "People", 2, 0, talk), ev(2, 10, 10, "People", 5, 0, fight), ev(3, 3, 8, "People", 4, 0, effects)]
    w("Map001.json", {"autoplayBgm": False, "autoplayBgs": False, "battleback1Name": "Grass", "battleback2Name": "Sky", "bgm": {"name": "", "pan": 0, "pitch": 100, "volume": 90}, "bgs": {"name": "", "pan": 0, "pitch": 100, "volume": 90}, "disableDashing": False, "displayName": "Pier", "encounterList": [], "encounterStep": 30, "height": height, "note": "", "parallaxLoopX": False, "parallaxLoopY": False, "parallaxName": "", "parallaxShow": True, "parallaxSx": 0, "parallaxSy": 0, "scrollType": 0, "specifyBattleback": True, "tilesetId": 1, "width": width, "data": layers, "events": events})
    print(out)


main()
