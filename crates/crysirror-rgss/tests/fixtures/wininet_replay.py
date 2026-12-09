# SPDX-License-Identifier: MPL-2.0
"""Run the Ruby → Win32 → host HTTP path in all three RGSS profiles."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import argparse
import json
import subprocess
import tempfile
import threading


def run_project(player, game, library, extension, origin, allowed, probe):
    data = game / "Data"
    data.mkdir(parents=True, exist_ok=True)
    name = f"Scripts.{extension}"
    ini = f"[Game]\nLibrary={library}\nScripts=Data\\{name}\nTitle=WinINet probe\n"
    (game / "Game.ini").write_text(ini)
    script = probe.replace("PROBE_URL", origin + "/bytes").replace("PROBE_ALLOWED", str(allowed).lower())
    pack = 'File.binwrite(ARGV[0], Marshal.dump([[1,"WinINet".b,Zlib.deflate(STDIN.read.b)]]))'
    subprocess.run(["ruby", "-rzlib", "-e", pack, data / name], input=script, text=True, check=True)
    qa = game.with_name(game.name + "-qa")
    grant = ["--allow-http-origin", origin] if allowed else []
    run = subprocess.run([player, "play", *grant, game, "--data-dir", qa, "--headless",
                          "--no-audio", "--frames", "1800"], stdout=subprocess.PIPE, timeout=90)
    report = json.loads(run.stdout)
    if run.returncode or report.get("error"):
        raise RuntimeError(f"{game.name}: {report.get('error')}")
    markers = list(qa.rglob("win32-result.txt"))
    assert len(markers) == 1 and markers[0].read_bytes() == b"passed", game.name


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("player", type=Path)
    parser.add_argument("--guest-addresses", action="store_true")
    args = parser.parse_args()
    player = args.player.resolve()
    requests = []

    class Server(BaseHTTPRequestHandler):
        def do_GET(self):
            requests.append((self.path, self.headers.get("User-Agent"), self.headers.get("X-Probe")))
            self.send_response(200)
            self.send_header("Content-Length", "5")
            self.end_headers()
            self.wfile.write(b"A\x00\xffBC")

    file = "wininet_guest_probe.rb" if args.guest_addresses else "wininet_probe.rb"
    probe = Path(__file__).with_name(file).read_text()
    editions = [("XP", "RGSS104E.dll", "rxdata"), ("VX", "RGSS202E.dll", "rvdata"),
                ("Ace", "System\\RGSS301.dll", "rvdata2")]
    with ThreadingHTTPServer(("127.0.0.1", 0), Server) as server, tempfile.TemporaryDirectory() as tmp:
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        origin = f"http://127.0.0.1:{server.server_port}"
        try:
            for edition, library, extension in editions:
                for allowed in (False, True):
                    name = f"{edition}-{'granted' if allowed else 'denied'}"
                    start = len(requests)
                    run_project(player, Path(tmp, name), library, extension, origin, allowed, probe)
                    assert requests[start:] == ([("/bytes", "RGSS probe", "yes")] if allowed else []), name
                    print(name, "passed", flush=True)
        finally:
            server.shutdown()
            worker.join()


if __name__ == "__main__":
    main()
