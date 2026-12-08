# SPDX-License-Identifier: MPL-2.0
"""Exercise guest memory and both CRT libraries from all three RGSS editions."""
from pathlib import Path
import argparse
import json
import re
import subprocess
from tempfile import TemporaryDirectory
from wininet_replay import run_project


def reference_paths(path):
    # The published Wine tests store separate A/W rows when their ABIs differ.
    source = path.read_text().split("static void test_path_manipulation(void)", 1)[1]
    table = source.split("tests[] =", 1)[1].split("};", 1)[0]
    cases = []
    for row in table.splitlines():
        if not row.strip().startswith('{"'):
            continue
        fields = re.findall(r'"(?:\\.|[^"\\])*"|\w+', row)
        if len(fields) not in (7, 9):
            raise ValueError(f"Unrecognized path test: {row}")
        if fields[7:] == ["TRUE", "TRUE"]:
            continue
        before, after = (list(json.loads(fields[i]).encode("ascii")) for i in (0, 6))
        cases.append([before, after, int(fields[5] == "TRUE")])
    if not cases:
        raise ValueError("No ANSI path tests in reference")
    return cases


def reference_opens(path):
    body = path.read_text().split("static void test_CreateFile(void)", 1)[1]
    table = body.split("td[] =", 1)[1].split("};", 1)[0]
    values = dict(CREATE_NEW=1, CREATE_ALWAYS=2, OPEN_EXISTING=3, OPEN_ALWAYS=4,
                  TRUNCATE_EXISTING=5, GENERIC_READ=0x80000000, GENERIC_WRITE=0x40000000,
                  FILE_WRITE_DATA=2, ERROR_INVALID_PARAMETER=87, ERROR_FILE_EXISTS=80,
                  ERROR_FILE_NOT_FOUND=2)
    values.update({"0": 0, "1": 1})
    cases = []
    for index, fields in re.findall(r"/\*\s*(\d+)\s*\*/\s*\{([^{}]+)\}", table):
        if int(index) != len(cases):
            raise ValueError("unexpected CreateFile reference row")
        row = []
        for field in fields.split(","):
            n = 0
            for flag in field.strip().split("|"):
                n |= values[flag.strip()]
            row.append(n)
        cases.append(row)
    if len(cases) != 27:
        raise ValueError("expected the Wine 10.0 open disposition cases")
    return cases


def resource_expectations(image):
    """Independent PE resource parse for the resource probe."""
    import struct
    pe = struct.unpack_from("<I", image, 0x3c)[0]
    count = struct.unpack_from("<H", image, pe + 6)[0]
    opt, size = pe + 24, struct.unpack_from("<H", image, pe + 20)[0]
    rva = struct.unpack_from("<I", image, opt + 96 + 16)[0]
    sections = [struct.unpack_from("<IIII", image, opt + size + i * 40 + 8) for i in range(count)]
    def offset(r):
        return next(raw + r - va for vs, va, rs, raw in sections if va <= r < va + max(vs, rs))
    base = offset(rva)
    def entries(at):
        named, ids = struct.unpack_from("<HH", image, base + at + 12)
        return [struct.unpack_from("<II", image, base + at + 16 + i * 8) for i in range(named + ids)]
    def leaf(kind, name):
        _, names = next(e for e in entries(0) if e[0] == kind)
        _, langs = next(e for e in entries(names & 0x7fffffff) if e[0] == name)
        _, data = entries(langs & 0x7fffffff)[0]
        r, n = struct.unpack_from("<II", image, base + data)
        return image[offset(r):offset(r) + n]
    version = leaf(16, 1)
    def node(at):
        length, vlen, kind = struct.unpack_from("<HHH", version, at)
        end = version.index(b"\0\0", at + 6)
        while (end - at - 6) % 2:
            end = version.index(b"\0\0", end + 1)
        key = version[at + 6:end].decode("utf-16le")
        value = (end + 2 + 3) & ~3
        vbytes = vlen * 2 if kind == 1 else vlen
        children = (value + vbytes + 3) & ~3
        return key, version[value:value + vbytes], children, at + length
    _, fixed, child, end = node(0)
    translation, file_version = None, None
    while child < end:
        key, _, sub, stop = node(child)
        if key == "VarFileInfo":
            _, value, _, _ = node(sub)
            translation = list(struct.unpack_from("<HH", value))
        if key == "StringFileInfo":
            table, _, s, tend = node(sub)
            while s < tend:
                k, v, _, nxt = node(s)
                if k == "FileVersion":
                    text = v.decode("utf-16le").rstrip("\0")
                    file_version = [table, text]
                s = (nxt + 3) & ~3
        child = (stop + 3) & ~3
    fv = "nil" if file_version is None else "[%s,%s]" % (json.dumps(file_version[0]), json.dumps(file_version[1]))
    return (f"VERSION_SIZE={len(version)}\nFIXED={list(struct.unpack_from('<13I', fixed))}\n"
            f"TRANSLATION={translation}\nFILE_VERSION={fv}\nICON_GROUP_SIZE={len(leaf(14, 1))}\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("player", type=Path)
    parser.add_argument("--probe", choices=("memory", "heap", "strings", "environment", "files", "disk_io", "events", "profile", "directories", "locale", "kernel", "resource", "user", "winmm", "crt", "guest", "native"), default="memory")
    parser.add_argument("--path-reference", type=Path, help="Wine 10 kernelbase/tests/path.c")
    parser.add_argument("--file-reference", type=Path, help="Wine 10 kernel32/tests/file.c")
    parser.add_argument("--profile-reference", type=Path, help="Wine 10 kernel32/tests/profile.c")
    parser.add_argument("--fullpath-reference", type=Path, help="Wine 10 ntdll/tests/path.c")
    parser.add_argument("--game-exe", type=Path, help="a local RGSS Game.exe for --probe resource (copied, never distributed)")
    args = parser.parse_args()
    player = args.player.resolve()
    script = Path(__file__).with_name(f"win32_{args.probe}_probe.rb").read_text()
    if args.probe == "guest":
        script = script.replace("# GUEST_SNIPPETS", Path(__file__).with_name("guest").joinpath("snippets.rb").read_text())
    if args.probe == "resource":
        if not args.game_exe:
            parser.error("--probe resource requires --game-exe")
        script = script.replace("# RESOURCE_EXPECTATIONS", resource_expectations(args.game_exe.read_bytes()))
    if args.fullpath_reference:
        if args.probe != "directories":
            parser.error("--fullpath-reference requires --probe directories")
        source = args.fullpath_reference.read_text()
        body = source.split("static void test_RtlGetFullPathName_U(void)", 1)[1]
        table = body.split("static const struct test tests[]", 1)[1].split("{ 0 }", 1)[0]
        atom = r'"(?:\\.|[^"\\])*"'
        rows = re.findall(r'\{\s*(' + atom + r'),\s*(' + atom + r'),\s*(' + atom + r'|NULL)', table)
        cases = [[json.loads(a), json.loads(b), None if c == "NULL" else json.loads(c)] for a, b, c in rows]
        if len(cases) != 68:
            raise ValueError("incomplete Wine full path test table")
        literal = json.dumps(cases).replace("null", "nil")
        script = script.replace("# FULL_PATH_REFERENCE", "cases += " + literal)
        print(f"{len(cases)} additional full path and filepart reference cases in A and W per edition", flush=True)
    if args.profile_reference:
        if args.probe != "profile":
            parser.error("--profile-reference requires --probe profile")
        table = args.profile_reference.read_text().split("struct _profileInt profileInt[]=", 1)[1].split("};", 1)[0]
        symbols = {"NULL": None, "SECTION": "Test", "KEY": "ProfileInt", "TESTFILE": "./reference.ini"}
        cases = []
        for row in re.findall(r"{([^{}]+)}", table):
            fields = [v.strip() for v in row.split(",")]
            if len(fields) != 6:
                raise ValueError(f"unexpected profile integer reference row: {row}")
            inputs = [symbols[v] if v in symbols else json.loads(v) for v in fields[:4]]
            cases.append([*inputs, int(fields[4]), int(fields[5].rstrip("U"))])
        if len(cases) != 25:
            raise ValueError("expected the Wine 10 profile integer table")
        # Ruby nil is the null pointer and W variants use real UTF-16 buffers.
        literal = json.dumps(cases).replace("null", "nil")
        script = script.replace("profile_reference = []", "profile_reference = " + literal)
        print(f"{len(cases)} profile integer reference cases in A and W per edition", flush=True)
    if args.file_reference:
        if args.probe != "disk_io":
            parser.error("--file-reference requires --probe disk_io")
        cases = reference_opens(args.file_reference)
        script = script.replace("file_reference = []", "file_reference = " + json.dumps(cases))
        print(f"{len(cases)} CreateFile reference cases per edition", flush=True)
    if args.path_reference:
        if args.probe != "strings":
            parser.error("--path-reference requires --probe strings")
        cases = reference_paths(args.path_reference)
        compare = """
        PATH_CASES.each do |before,after,changed|
          buf=before.pack("C*")+"\\0TAIL"
          eq(remove.call(buf),changed,"reference path status #{before.inspect}")
          eq(buf.byteslice(0,after.size+1),after.pack("C*")+"\\0","reference path output #{before.inspect}")
        end
        """
        script = script.replace("# PATH_REFERENCE", compare.replace("PATH_CASES", json.dumps(cases)))
        print(f"{len(cases)} ANSI reference path cases per edition", flush=True)
    with TemporaryDirectory() as root:
        for name, library, ext in [("XP", "RGSS104E.dll", "rxdata"),
                                   ("VX", "RGSS202E.dll", "rvdata"),
                                   ("Ace", r"System\RGSS301.dll", "rvdata2")]:
            if args.probe == "resource":
                Path(root, name).mkdir()
                Path(root, name, "Game.exe").write_bytes(args.game_exe.read_bytes())
            if args.probe == "native":
                Path(root, name).mkdir()
                for dll in ("testdll.dll", "dep.dll", "res.dll"):
                    Path(root, name, dll).write_bytes(Path(__file__).with_name("native").joinpath(dll).read_bytes())
            run_project(player, Path(root, name), library, ext, "", False, script)
            if args.probe == "directories":
                game = Path(root, name)
                qa = game.with_name(name + "-qa")
                assert not (game / "outer").exists() and not (game / "Windows").exists()
                profiles = list(qa.rglob("global.ini"))
                assert len(profiles) == 1 and profiles[0].parent.name == "Windows"
                assert profiles[0].read_bytes() == b"[a]\r\nb=41\r\n"
                assert not list(qa.rglob("outer"))
            if args.probe == "files":
                ini = Path(root, name, "Game.ini").read_text()
                assert ini == f"[Game]\nLibrary={library}\nScripts=Data\\Scripts.{ext}\nTitle=WinINet probe\n"
            if args.probe == "profile":
                game = Path(root, name)
                qa = game.with_name(name + "-qa")
                assert "Custom" not in (game / "Game.ini").read_text()
                assert not (game / "qa.ini").exists()
                edited = list(qa.rglob("wide.ini"))
                assert len(edited) == 1
                assert edited[0].read_bytes().decode("utf-16") == "[Sect]\r\nPlace=値\r\n"
                restarted = subprocess.run([player, "play", game, "--data-dir", qa, "--headless",
                                            "--no-audio", "--frames", "1800"],
                                           stdout=subprocess.PIPE, check=True, timeout=90)
                assert not json.loads(restarted.stdout).get("error")
                markers = list(qa.rglob("profile-reopened.txt"))
                assert len(markers) == 1 and markers[0].read_bytes() == b"passed"
            if args.probe == "disk_io":
                assert not (Path(root, name) / "Data" / "IO-Result.bin").exists()
                assert not (Path(root, name) / "名.bin").exists()
                qa = Path(root, name + "-qa")
                for filename in ("IO-Result.bin", "名.bin"):
                    files = list(qa.rglob(filename))
                    assert len(files) == 1 and files[0].read_bytes() == b"", (name, filename)
                saved = list(qa.rglob("persisted-io.bin"))
                assert len(saved) == 1 and saved[0].read_bytes() == b"state\x00\xff" * 1280
                replay = subprocess.run([player, "play", Path(root, name), "--data-dir", qa,
                                         "--headless", "--no-audio", "--frames", "1800"],
                                        stdout=subprocess.PIPE, check=True, timeout=90)
                assert not json.loads(replay.stdout).get("error")
                markers = list(qa.rglob("io-reopened.txt"))
                assert len(markers) == 1 and markers[0].read_bytes() == b"reopened"
            print(f"{name}: {args.probe} assertions passed", flush=True)


if __name__ == "__main__":
    main()
