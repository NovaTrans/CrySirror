# SPDX-License-Identifier: MPL-2.0
def api(name,args); Win32API.new("kernel32",name,args,"l"); end
# Win32API integer results are signed; constants below are written as
# unsigned DWORDs, so integers are compared modulo 2**32.
def dword_of(v)
  v.is_a?(Integer) && v>=-0x80000000 && v<=0xffffffff ? v & 0xffffffff : v
end
def eq(got,want,why)
  got=dword_of(got); want=dword_of(want)
  raise "#{why}: #{got.inspect} expected #{want.inspect}" unless got==want
end
create=api("CreateEventA","pllp")
set=api("SetEvent","l")
reset=api("ResetEvent","l")
pulse=api("PulseEvent","l")
wait=api("WaitForSingleObject","ll")
multi=api("WaitForMultipleObjects","lpll")
last=api("GetLastError","")
close=api("CloseHandle","l")
m=create.call(0,1,0,"scene")
again=create.call(0,0,1,"Local\\scene")
eq(last.call,183,"reopen local object")
raise "did not duplicate handle" if m==again
a=create.call(0,0,0,0)
eq(wait.call(again,0),258,"reopening retains prior state")
eq(set.call(again),1,"signal named manual event")
eq(wait.call(m,0),0,"manual ready")
eq(wait.call(again,0),0,"manual remains signaled")
eq(close.call(m),1,"close first reference")
eq(wait.call(m,0),0xffffffff,"stale handle")
eq(last.call,6,"invalid handle error")
eq(reset.call(again),1,"reset")
eq(set.call(a),1,"signal auto")
eq(multi.call(2,[again,a].pack("V*"),1,0),258,"wait-all incomplete")
eq(multi.call(2,[again,a].pack("V*"),0,0),1,"incomplete wait-all did not consume auto")
eq(wait.call(a,0),258,"auto consumed")
set.call(again)
set.call(a)
eq(multi.call(2,[again,a].pack("V*"),0,0),0,"lowest ready index")
eq(multi.call(2,[again,a].pack("V*"),1,0),0,"all signaled")
eq(wait.call(a,0),258,"all consumed auto")
eq(wait.call(again,0),0,"all retains manual")
eq(pulse.call(again),1,"pulse")
eq(wait.call(again,0),258,"pulse not retained")
t=api("GetTickCount","")
start=t.call
eq(wait.call(a,4),258,"finite wait timeout")
raise "returned before timeout" if ((t.call-start)&0xffffffff)<4
eq(multi.call(0,0,0,0),0xffffffff,"empty set")
eq(last.call,87,"bad count")
g=create.call(0,0,1,"Global\\scene")
eq(wait.call(g,0),0,"global independent")
eq(wait.call(again,0),258,"local independent")
# A synchronous positioned transfer signals the supplied event and fills IOSB.
fd=api("CreateFileA","pllplll").call("Game.ini",0x80000000,3,0,3,0,0)
buf="?"*10
rd=api("ReadFile","lplpp")
ov=[0,0,0,0,a|1].pack("V*")
eq(rd.call(fd,buf,6,0,ov),1,"read with tagged event")
eq(ov.unpack("V*")[0,2],[0,6],"I/O completion status")
eq(buf.byteslice(0,6),"[Game]","real read")
eq(wait.call(a,0),0,"I/O signaled event")
eq(wait.call(a,0),258,"completion consumed")
nt=Win32API.new("ntdll.dll","NtReadFile","llllpplpp","l")
mark=Win32API.new("kernel32","SetLastError","l","v")
mark.call(2001)
iosb="?"*8+"TAIL"
eq(nt.call(fd,a,0,0,iosb,buf,6,[0,0].pack("V*"),0),0,"direct NT read")
eq(iosb,[0,6].pack("V*")+"TAIL","NT IOSB")
eq(last.call,2001,"NT preserves Win32 last error")
eq(wait.call(a,0),0,"NT read event")
eq(nt.call(fd,0,0,0,iosb,buf,1,[4096,0].pack("V*"),0),0xc0000011,"NT EOF status")
eq(iosb,[0xc0000011,0].pack("V*")+"TAIL","NT EOF IOSB")
eq(nt.call(fd,0,0,0,iosb,buf,1,0,0),0xc0000011,"sequential NT EOF")
eq(last.call,2001,"NT EOF preserves Win32 last error")
old=iosb.dup
eq(nt.call(0,0,0,0,iosb,buf,1,0,0),0xc0000008,"NT invalid handle")
eq(iosb,old,"early failure preserves IOSB")
eq(nt.call(fd,0,1,0,iosb,buf,1,0,0),0xc00000bb,"unsupported guest APC")
eq(nt.call(fd,0,0,0,iosb,buf,1,0,[1].pack("V")),0xc00000bb,"unsupported NT lock key")
eq(close.call(fd),1,"close disk handle")
eq(close.call(again),1,"last reference closes name")
fresh=create.call(0,0,1,"scene")
eq(last.call,0,"fresh object")
eq(wait.call(fresh,0),0,"new initial state")
eq(wait.call(fresh,0),258,"new reset mode")
[fresh,g,a].each {|h| eq(close.call(h),1,"close event")}
File.open("win32-result.txt","wb"){|f|f.write("passed")}
loop { Graphics.update }
