# SPDX-License-Identifier: MPL-2.0
def api(name, args, result="l")
  Win32API.new("winmm",name,args,result)
end
def k32(name, args, result="l")
  Win32API.new("kernel32",name,args,result)
end
# Win32API integer results are signed; constants below are written as
# unsigned DWORDs, so integers are compared modulo 2**32.
def dword_of(v)
  v.is_a?(Integer) && v>=-0x80000000 && v<=0xffffffff ? v & 0xffffffff : v
end
def eq(got,want,label)
  got=dword_of(got); want=dword_of(want)
  got=got.unpack("C*") if got.is_a?(String)
  want=want.unpack("C*") if want.is_a?(String)
  raise "#{label}: #{got.inspect} expected #{want.inspect}" unless got==want
end
def at(s,i,n)
  s.respond_to?(:byteslice) ? s.byteslice(i,n) : s[i,n]
end
# 0.5 s of 22050 Hz mono 16-bit silence with a short square wave.
rate=22050
pcm=(0...(rate/2)).map{|i| (i/50)%2==0 ? 3000 : -3000}.pack("s*")
fmt=[1,1,rate,rate*2,2,16].pack("vvVVvv")
wav="RIFF"+[36+pcm.size].pack("V")+"WAVEfmt "+[16].pack("V")+fmt+"data"+[pcm.size].pack("V")+pcm
File.open("tone.wav","wb"){|f| f.write(wav)}
mci=api("mciSendStringA","pplp")
out="\0"*128
eq(mci.call("open \"tone.wav\" type waveaudio alias tone",out,128,0),0,"MCI open")
eq(mci.call("status tone length",out,128,0),0,"status length")
len=out.unpack("Z*")[0].to_i
eq(len>=450 && len<=550,true,"length #{len}")
eq(mci.call("status tone mode",out,128,0),0,"status mode")
eq(out.unpack("Z*")[0],"stopped","stopped before play")
eq(mci.call("play tone",out,128,0),0,"play")
eq(mci.call("status tone mode",out,128,0),0,"mode while playing")
eq(out.unpack("Z*")[0],"playing","playing")
eq(mci.call("setaudio tone volume to 500",out,128,0),0,"setaudio")
eq(mci.call("status tone volume",out,128,0),0,"volume")
eq(out.unpack("Z*")[0],"500","volume value")
eq(mci.call("pause tone",out,128,0),0,"pause")
eq(mci.call("status tone mode",out,128,0),0,"paused mode")
eq(out.unpack("Z*")[0],"paused","paused")
eq(mci.call("resume tone",out,128,0),0,"resume")
eq(mci.call("seek tone to start",out,128,0),0,"seek")
eq(mci.call("play tone wait",out,128,0),0,"play wait")
eq(mci.call("status tone mode",out,128,0),0,"mode after wait")
eq(out.unpack("Z*")[0],"stopped","stopped after wait")
eq(mci.call("open \"tone.wav\" alias tone",out,128,0),289,"duplicate alias")
eq(mci.call("play nosuch.wav",out,128,0),275,"auto-open missing file")
eq(mci.call("play nosuch",out,128,0),263,"unknown device")
eq(mci.call("frobnicate tone",out,128,0),261,"unrecognized command")
eq(mci.call("close tone",out,128,0),0,"close")
eq(mci.call("status tone mode",out,128,0),263,"closed device")
err="\0"*256
eq(api("mciGetErrorStringA","lpl").call(263,err,256),1,"error text")
eq(err.unpack("Z*")[0].include?("not open"),true,"error message")
# PlaySound from memory, synchronously.
eq(api("PlaySoundA","pll").call(wav,0,4),1,"PlaySound SND_MEMORY|SND_SYNC")
eq(api("PlaySoundA","pll").call("missing.wav",0,0x20003),0,"missing file")
eq(api("sndPlaySoundA","pl").call("tone.wav",1),1,"sndPlaySound async")
eq(api("PlaySoundA","pll").call(0,0,0),1,"stop sound")
# waveOut with an event callback.
eq(api("waveOutGetNumDevs","").call,1,"one wave device")
caps="\0"*52
eq(api("waveOutGetDevCapsA","lpl").call(0,caps,52),0,"caps")
eq(at(caps,44,2).unpack("v")[0],2,"stereo")
ev=k32("CreateEventA","pllp").call(0,0,0,0)
h="\0"*4
wfx=fmt+"\0\0"
eq(api("waveOutOpen","plplll").call(h,-1,wfx,ev,0,0x50000),0,"waveOutOpen")
h=h.unpack("V")[0]
k32("WaitForSingleObject","ll").call(ev,0)
mem=k32("VirtualAlloc","llll").call(0,65536,0x3000,4)
Win32API.new("vcruntime140","memcpy","ppl","l").call(mem+64,pcm[0,8820],8820)
hdr=[mem+64,8820,0,0,0,0,0,0].pack("V8")
Win32API.new("vcruntime140","memcpy","ppl","l").call(mem,hdr,32)
eq(api("waveOutPrepareHeader","lll").call(h,mem,32),0,"prepare")
eq(api("waveOutWrite","lll").call(h,mem,32),0,"write")
eq(api("waveOutClose","l").call(h),33,"still playing")
eq(k32("WaitForSingleObject","ll").call(ev,3000),0,"done event")
flags="\0"*4
Win32API.new("vcruntime140","memcpy","ppl","v").call(flags,mem+16,4)
eq(flags.unpack("V")[0]&0x13,0x03,"WHDR_DONE|PREPARED")
pos=[4,0,0].pack("V3")
eq(api("waveOutGetPosition","lpl").call(h,pos,12),0,"position")
eq(pos.unpack("V2"),[4,8820],"bytes played")
eq(api("waveOutUnprepareHeader","lll").call(h,mem,32),0,"unprepare")
eq(api("waveOutClose","l").call(h),0,"close")
eq(api("waveOutOpen","plplll").call(h="\0"*4,0,[2,1,1,1,1,1].pack("vvVVvv")+"\0\0",0,0,1),32,"bad format query")
# Timers, joystick, MIDI and mixer.
tc="\0"*8
eq(api("timeGetDevCaps","pl").call(tc,8),0,"time caps")
eq(tc.unpack("V2"),[1,1000000],"period range")
eq(api("timeBeginPeriod","l").call(1),0,"begin period")
eq(api("timeEndPeriod","l").call(1),0,"end period")
eq(api("timeEndPeriod","l").call(1),97,"unbalanced end")
tev=k32("CreateEventA","pllp").call(0,0,0,0)
tid=api("timeSetEvent","lllll").call(20,1,tev,0,0x10)
eq(tid!=0,true,"event timer")
eq(k32("WaitForSingleObject","ll").call(tev,1000),0,"timer signaled the event")
eq(api("joyGetNumDevs","").call,16,"joystick slots")
ji=[52,255].pack("V2")+"\0"*44
eq(api("joyGetPosEx","lp").call(0,ji),167,"no controller attached")
# MIDI output: device 0 is the shared live General MIDI synthesizer.
eq(api("midiOutGetNumDevs","").call,1,"one MIDI output")
eq(api("midiInGetNumDevs","").call,0,"no MIDI input")
caps="\0"*52
eq(api("midiOutGetDevCapsA","lpl").call(0,caps,52),0,"MIDI caps")
eq(at(caps,8,28),"Microsoft GS Wavetable Synth","synth name")
eq(at(caps,40,2).unpack("v")[0],7,"MOD_SWSYNTH")
eq(api("midiOutGetDevCapsA","lpl").call(5,caps,52),2,"bad MIDI device")
eq(api("midiOutOpen","pllll").call("\0"*4,3,0,0,0),2,"MIDI device id")
hm="\0"*4
eq(api("midiOutOpen","pllll").call(hm,0,0,0,0),0,"midiOutOpen")
mo=hm.unpack("V")[0]
eq(api("midiOutShortMsg","ll").call(mo,0x7f3c90),0,"note on")
eq(api("midiOutShortMsg","ll").call(mo,0x003c),0,"running status note off")
eq(api("midiOutSetVolume","ll").call(mo,0x8000ffff),0,"MIDI volume")
v="\0"*4
eq(api("midiOutGetVolume","lp").call(mo,v),0,"MIDI volume read")
eq(v.unpack("V")[0],0x8000ffff,"MIDI volume value")
# A long message (GM System On) from guest memory.
mem=k32("VirtualAlloc","llll").call(0,8192,0x3000,4)
copy=Win32API.new("kernel32","RtlMoveMemory","lpl","v")
peek=Win32API.new("kernel32","RtlMoveMemory","pll","v")
sysex=[0xf0,0x7e,0x7f,0x09,0x01,0xf7].pack("C*")
copy.call(mem+256,sysex,6)
hdr=mem
copy.call(hdr,[mem+256,6,6,0,0,0,0,0].pack("V*")+"\0"*32,64)
eq(api("midiOutLongMsg","lll").call(mo,hdr,64),64,"unprepared long message")
eq(api("midiOutPrepareHeader","lll").call(mo,hdr,64),0,"prepare MIDIHDR")
eq(api("midiOutLongMsg","lll").call(mo,hdr,64),0,"long message")
f="\0"*4; peek.call(f,hdr+16,4)
eq(f.unpack("V")[0] & 3,3,"MHDR_DONE|MHDR_PREPARED")
eq(api("midiOutUnprepareHeader","lll").call(mo,hdr,64),0,"unprepare MIDIHDR")
eq(api("midiOutReset","l").call(mo),0,"midiOutReset")
text="\0"*128
eq(api("midiOutGetErrorTextA","lpl").call(64,text,128),0,"MIDI error text")
eq(text.unpack("Z*")[0][0,22],"The MIDI header was no","MIDIERR_UNPREPARED text")
eq(api("midiOutClose","l").call(mo),0,"midiOutClose")
eq(api("midiOutShortMsg","ll").call(mo,0x90),5,"closed MIDI handle")
# A MIDI stream: 480 PPQN at 500000 us/quarter, completion on an event.
event=k32("CreateEventA","llll").call(0,0,0,0)
hs="\0"*4
eq(api("midiStreamOpen","ppllll").call(hs,[0].pack("V"),1,event,0,0x50000),0,"midiStreamOpen")
ms=hs.unpack("V")[0]
prop=[8,480].pack("VV")
eq(api("midiStreamProperty","lpl").call(ms,prop,0x80000001),0,"set time division")
prop=[8,0].pack("VV")
eq(api("midiStreamProperty","lpl").call(ms,prop,0x40000002),0,"get tempo")
eq(prop.unpack("VV")[1],500000,"default tempo")
events=[0,0,0x7f3c90, 48,0,0x40000000|0x003c80, 48,0,0x003e90].pack("V*")
copy.call(mem+1024,events,events.size)
sh=mem+512
copy.call(sh,[mem+1024,events.size,events.size,0,0,0,0,0].pack("V*")+"\0"*32,64)
eq(api("midiOutPrepareHeader","lll").call(ms,sh,64),0,"prepare stream header")
eq(api("midiStreamOut","lll").call(ms,sh,64),0,"midiStreamOut")
k32("ResetEvent","l").call(event)
eq(api("midiStreamRestart","l").call(ms),0,"midiStreamRestart")
# The stream runs on the multimedia clock (about 100 ms here); each
# callback signals the event.
k32("Sleep","l").call(300)
eq(k32("WaitForSingleObject","ll").call(event,0),0,"MOM_POSITIONCB or MOM_DONE signals")
peek.call(f,sh+16,4)
eq(f.unpack("V")[0] & 1,1,"stream buffer done")
peek.call(f,sh+28,4)
eq(f.unpack("V")[0],12,"position callback offset")
mmt=[0x20,0].pack("VV")+"\0"*4
eq(api("midiStreamPosition","lpl").call(ms,mmt,12),0,"stream position")
eq(mmt.unpack("VV")[0],0x20,"TIME_TICKS")
eq(mmt.unpack("VV")[1]>=96,true,"ticks advanced")
eq(api("midiStreamStop","l").call(ms),0,"midiStreamStop")
eq(api("midiStreamClose","l").call(ms),0,"midiStreamClose")
eq(api("mixerGetNumDevs","").call,1,"one mixer")
mx="\0"*4
eq(api("mixerOpen","pllll").call(mx,0,0,0,0),0,"mixer open")
mx=mx.unpack("V")[0]
line=[168].pack("V")+"\0"*164
eq(api("mixerGetLineInfoA","lpl").call(mx,line,0),0,"line info")
eq(at(line,24,4).unpack("V")[0],4,"speakers")
eq(api("mixerClose","l").call(mx),0,"mixer close")
File.open("win32-result.txt","wb"){|f| f.write("passed")}
loop { Graphics.update }
