# SPDX-License-Identifier: MPL-2.0
"""Run the same Win32 system-API probe through the three RGSS player profiles."""
from datetime import datetime
import sys
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from wininet_replay import run_project


def main():
    player = Path(sys.argv[1]).resolve()
    probe = Path(__file__).with_name("win32_system_probe.rb").read_text()
    profiles = [("XP", "RGSS104E.dll", "rxdata"), ("VX", "RGSS202E.dll", "rvdata"),
                ("Ace", "System\\RGSS301.dll", "rvdata2")]
    with TemporaryDirectory() as tmp:
        for edition, library, ext in profiles:
            ticks = time.time_ns() // 100 + 116444736000000000
            offset = int(datetime.now().astimezone().utcoffset().total_seconds())
            script = probe.replace("HOST_START_TICKS", str(ticks)).replace("HOST_UTC_OFFSET", str(offset))
            run_project(player, Path(tmp, edition), library, ext, "", False, script)
            print(edition, "passed", flush=True)


if __name__ == "__main__":
    main()
