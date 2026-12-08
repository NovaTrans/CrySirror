# SPDX-License-Identifier: MPL-2.0
def api(name,args,result="l")
  Win32API.new("kernel32",name,args,result)
end
# Win32API integer results are signed; constants below are written as
# unsigned DWORDs, so integers are compared modulo 2**32.
def dword_of(v)
  v.is_a?(Integer) && v>=-0x80000000 && v<=0xffffffff ? v & 0xffffffff : v
end
def eq(actual,expected,why)
  actual=dword_of(actual); expected=dword_of(expected)
  raise "#{why}: #{actual.inspect} expected #{expected.inspect}" unless actual==expected
end
open_disk=api("_lopen","PI","I")
close=api("_lclose","i","i")
read=api("_lread","lpl")
hread=api("_hread","ipl","i")
seek=api("_llseek","lll","i")
size=api("GetFileSize","lp")
kind=api("GetFileType","l")
set_end=api("SetEndOfFile","l")
seek64=api("SetFilePointer","llpl")
last=api("GetLastError","")
mark=api("SetLastError","l","v")
src=File.open("Game.ini","rb"){|f|f.read}
h=open_disk.call("C:\\Game.ini",0)
raise "game INI open #{last.call}" if h==-1
eq(kind.call(h),1,"disk type")
hi="????TAIL"
eq(size.call(h,hi),src.bytesize,"game INI size")
eq(hi,"\0"*4+"TAIL","high size output")
buf="?"*256
eq(read.call(h,buf,6),6,"read six")
eq(buf.byteslice(0,7),src.byteslice(0,6)+"?","read prefix sentinel")
eq(seek.call(h,-3,1),3,"relative back")
eq(hread.call(h,buf,6),6,"signed long read")
eq(buf.byteslice(0,6),src.byteslice(3,6),"overlap read")
eq(seek.call(h,-1,0),-1,"negative seek")
eq(last.call,131,"negative seek error")
eq(seek.call(h,0,1),9,"failed seek retained cursor")
eq(seek.call(h,-2,2),src.bytesize-2,"end relative")
eq(read.call(h,buf,100),2,"short final read")
eq(read.call(h,0,100),0,"EOF")
eq(set_end.call(h),0,"read only")
eq(last.call,5,"write access error")
hi=[0].pack("V")+"TAIL"
mark.call(123)
eq(seek64.call(h,0xffffffff,hi,0),0xffffffff,"successful ambiguous low word")
eq(last.call,0,"success disambiguated")
hi=[1].pack("V")
eq(seek64.call(h,2,hi,0),2,"more than four GiB")
eq(hi.unpack("V")[0],1,"64 bit result high")
hi=[0xffffffff].pack("V")
eq(seek64.call(h,0xfffffffc,hi,1),0xfffffffe,"subtract across four GiB boundary")
eq(hi.unpack("V")[0],0,"borrow into high half")
eq(close.call(h),0,"close")
eq(close.call(h),-1,"stale handle")
eq(kind.call(h),0,"unknown handle")
eq(last.call,6,"invalid handle error")
# Actual game asset opened for editing; all mutation stays in the save overlay.
rw=open_disk.call("Game.ini",0x42)
ro=open_disk.call("gAmE.iNi",0x40)
raise "shared handles #{last.call}" if rw==-1 || ro==-1 || rw==ro
eq(open_disk.call("Game.ini",0x20),-1,"new sharing mode incompatible with existing writer")
eq(last.call,32,"sharing violation")
eq(open_disk.call("Game.ini",0x10),-1,"exclusive collision")
eq(seek.call(rw,5,0),5,"truncate cursor")
eq(set_end.call(rw),1,"truncate")
eq(size.call(ro,0),5,"other existing handle sees changed size")
eq(read.call(ro,buf,20),5,"short read after truncate")
eq(buf.byteslice(0,5),src.byteslice(0,5),"retained prefix")
eq(seek.call(rw,14,0),14,"seek past EOF")
eq(set_end.call(rw),1,"extend")
eq(read.call(ro,buf,90),9,"read extension")
eq(buf.byteslice(0,9),"\0"*9,"extension bytes")
eq(File.open("Game.ini","rb"){|f| f.read},src.byteslice(0,5)+"\0"*9,"Ruby reads same overlay")
eq(close.call(ro),0,"close reader")
eq(close.call(rw),0,"close writer")
h=open_disk.call("Game.ini",0x31)
eq(hread.call(h,buf,2),-1,"write-only read fails")
eq(last.call,5,"denied read")
eq(open_disk.call("Game.ini",0x40),-1,"existing deny-read prevents open")
eq(close.call(h),0,"release share restriction")
# Large file read into guest memory across several transfer chunks and pages.
payload=("abcdefgh"+"\0")*2500
File.open("large.bin","wb"){|f| f.write(payload)}
h=open_disk.call("large.bin",0)
mem=api("VirtualAlloc","llll").call(0,32768,0x3000,4)
cmp=Win32API.new("vcruntime140","memcmp","ppl","i")
eq(read.call(h,mem+4093,payload.bytesize),payload.bytesize,"large address read")
eq(cmp.call(mem+4093,payload,payload.bytesize),0,"exact stream")
eq(seek.call(h,0,0),0,"rewind")
eq(read.call(h,"x",8),0xffffffff,"short buffer")
eq(seek.call(h,0,1),0,"failed copy does not consume")
eq(close.call(h),0,"close large file")
eq(api("VirtualFree","lll").call(mem,0,0x8000),1,"release memory")
eq(open_disk.call("no-such-name.bin",0),-1,"missing file")
eq(last.call,2,"missing file error")
eq(open_disk.call("Z:\\elsewhere",0),-1,"unmapped drive")
File.open("win32-result.txt","wb"){|f|f.write("passed")}
loop { Graphics.update }
