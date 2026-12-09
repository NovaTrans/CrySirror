# SPDX-License-Identifier: MPL-2.0
"""Prove an Ace-prepared bank is reused by the mixer; only touch a private copy."""
import argparse
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import time

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("soundfont", type=Path)
    parser.add_argument("output", type=Path)
    args=parser.parse_args()
    args.output.mkdir(parents=True,exist_ok=True)
    root=Path(tempfile.mkdtemp(prefix="midi-",dir=args.output)).resolve()
    print(root,flush=True)
    p=root/"project"
    (p/"Data").mkdir(parents=True)
    bank=root/"private.sf2"
    shutil.copyfile(args.soundfont,bank)
    (p/"Game.ini").write_text("[Game]\nLibrary=RGSS301.dll\nScripts=Data/Scripts.rvdata2\n")
    events=bytes.fromhex("00 c0 00 00 90 45 64 83 60 80 45 00 00 ff 2f 00")
    (p/"Note.mid").write_bytes(b"MThd"+struct.pack(">IHHH",6,0,1,480)+b"MTrk"+struct.pack(">I",len(events))+events)
    script="""Audio.setup_midi
File.open("Ready.flag","wb"){|f|f.write("ready")}
until File.exist?("Moved.flag");Graphics.update;end
Audio.setup_midi
Audio.bgm_play("Note",100,100,9000)
30.times{Graphics.update}
raise "MIDI position should be unavailable" unless Audio.bgm_pos==0
Audio.bgm_stop
File.open("Done.flag","wb"){|f|f.write("done")}
loop{Graphics.update}
"""
    subprocess.run(["ruby","-rzlib","-e","File.binwrite(ARGV[0],Marshal.dump([[1,'MIDI',Zlib.deflate(STDIN.read)]]))",
                    p/"Data"/"Scripts.rvdata2"],input=script,text=True,check=True)
    env=dict(os.environ,CRYSIRROR_MIDI_SOUNDFONT=str(bank),CRYSIRROR_OFFSCREEN_PACING_MS="2")
    cmd=[args.binary.resolve(),"play",p,"--headless","--no-audio","--frames","400","--capture",root/"frame.png",
         "--data-dir",root/"qa"]
    with (root/"play.json").open("w") as result,(root/"play.log").open("w") as log:
        with subprocess.Popen(cmd,env=env,stdout=result,stderr=log) as proc:
            for _ in range(400):
                flag=next((root/"qa").rglob("Ready.flag"),None)
                if flag or proc.poll() is not None:
                    break
                time.sleep(.025)
            assert flag,"bank preparation did not finish"
            bank.rename(root/"prepared-only.sf2")
            flag.with_name("Moved.flag").write_bytes(b"moved")
            assert proc.wait(timeout=15)==0,(root/"play.log").read_text()
    rt=json.loads((root/"play.json").read_text())["runtime"]
    assert next((root/"qa").rglob("Done.flag")).read_bytes()==b"done"
    assert rt["channel_audio"]["peak"]>0.005 and rt["channel_audio"]["rejected"]==0
    print("prepared MIDI mixer peak",rt["channel_audio"]["peak"])
    # A new client cannot inherit the parsed private bank. A corrupt bank
    # must fail at setup, even before the first MIDI playback request.
    bank.write_bytes(b"invalid SF2")
    cmd[-1]=root/"new-client"
    with (root/"invalid.json").open("w") as result,(root/"invalid.log").open("w") as log:
        invalid=subprocess.run(cmd,stdout=result,stderr=log,env=env)
    assert invalid.returncode and "GM SoundFont" in (root/"invalid.log").read_text()
    assert not list((root/"new-client").rglob("Ready.flag"))

if __name__=="__main__":
    main()
