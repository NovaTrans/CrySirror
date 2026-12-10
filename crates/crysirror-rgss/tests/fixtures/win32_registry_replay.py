# SPDX-License-Identifier: MPL-2.0
"""Create a Hive from RGSS, then reopen it in a new player process."""
import json
from pathlib import Path
import subprocess
import argparse
from tempfile import TemporaryDirectory
from wininet_replay import run_project


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("player", type=Path)
    parser.add_argument("--guest-addresses", action="store_true")
    args = parser.parse_args()
    player = args.player.resolve()
    file = "win32_registry_guest_probe.rb" if args.guest_addresses else "win32_registry_probe.rb"
    probe = Path(__file__).with_name(file).read_text()
    profiles = [("XP", "RGSS104E.dll", "rxdata"), ("VX", "RGSS202E.dll", "rvdata"),
                ("Ace", "System\\RGSS301.dll", "rvdata2")]
    with TemporaryDirectory() as tmp:
        for edition, library, extension in profiles:
            project = Path(tmp, edition)
            run_project(player, project, library, extension, "", False, probe)
            qa = Path(tmp, edition + "-qa")
            run = subprocess.run([player, "play", project, "--data-dir", qa, "--headless", "--no-audio",
                                  "--frames", "1800"], timeout=90, stdout=subprocess.PIPE)
            report = json.loads(run.stdout)
            if run.returncode or report.get("error"):
                raise RuntimeError(f"{edition}: {report.get('error')}")
            marker, = qa.rglob("registry-reopened.txt")
            assert marker.read_bytes() == b"passed"
            print(edition, "write/close/restart/read passed", flush=True)


if __name__ == "__main__":
    main()
