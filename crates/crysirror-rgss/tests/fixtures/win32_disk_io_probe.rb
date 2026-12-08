# SPDX-License-Identifier: MPL-2.0
def api(name, args, ret="l")
  Win32API.new("kernel32.dll",name,args,ret)
end
# Win32API integer results are signed; constants below are written as
# unsigned DWORDs, so integers are compared modulo 2**32.
def dword_of(v)
  v.is_a?(Integer) && v>=-0x80000000 && v<=0xffffffff ? v & 0xffffffff : v
end
def eq(got,want,label)
  got=dword_of(got); want=dword_of(want)
  raise "#{label}: #{got.inspect} expected #{want.inspect}" unless got==want
end
def ov(lo,hi=0)
  [0,0,lo,hi,0].pack("V*")+"TAIL"
end
open_a=api("CreateFileA","pllplll")
open_w=api("CreateFileW","pllplll")
rd=api("ReadFile","lplpp")
wr=api("WriteFile","lplpp")
close=api("CloseHandle","l")
flush=api("FlushFileBuffers","l")
tell=api("SetFilePointer","llpl")
size=api("GetFileSize","lp")
last=api("GetLastError","")
read=0x80000000
write=0x40000000
bad=0xffffffff
persistent="persisted-io.bin"
payload=("state"+[0,255].pack("C*"))*1280
if FileTest.exist?(persistent)
  g=open_a.call(persistent,read,1,0,3,0,0)
  raise "second process open #{last.call}" if g==bad
  buf="?"*(payload.bytesize+1)
  count="?"*4
  eq(rd.call(g,buf,payload.bytesize+1,count,0),1,"second process read")
  eq(count.unpack("V")[0],payload.bytesize,"persistent count")
  eq(buf,payload+"?","second process recovered full contents")
  eq(close.call(g),1,"second process close")
  File.open("io-reopened.txt","wb"){|f|f.write("reopened")}
  loop { Graphics.update }
end
file="Data/IO-Result.bin"
eq(open_a.call("absent/f.bin",write,3,0,1,0,0),bad,"absent parent")
eq(last.call,3,"path not found")
h=open_a.call(file,read|write,3,0,1,128,0)
raise "create file: #{last.call}" if h==bad
eq(open_a.call(file,read,3,0,1,0,0),bad,"atomic create collision")
eq(last.call,80,"file exists")
ro=open_w.call((file.unpack("C*")+[0]).pack("v*"),read,3,0,4,0,0)
raise "wide open: #{last.call}" if ro==bad
eq(last.call,183,"OPEN_ALWAYS existing")
n="????TAIL"
eq(wr.call(h,"abcd\0fgh",8,n,0),1,"write binary")
eq(n,[8].pack("V")+"TAIL","DWORD write count")
eq(tell.call(h,0,0,1),8,"after write")
c=ov(2)
eq(wr.call(h,"XY",2,n,c),1,"positioned write")
eq(c,[0,2,2,0,0].pack("V*")+"TAIL","write IOSB and untouched offset")
eq(tell.call(h,0,0,1),4,"write position from offset")
eq(wr.call(h,"bad",0,n,0),1,"zero-length write")
eq(size.call(h,0),8,"zero-length write does not truncate")
eq(flush.call(h),1,"provider flush")
eq(flush.call(ro),0,"read-only flush")
eq(last.call,5,"flush access error")
buf="?"*18
eq(rd.call(ro,buf,15,n,0),1,"short shared read")
eq(buf.byteslice(0,9),"abXY\0fgh?","prefix and suffix survived overwrite")
eq(n.unpack("V")[0],8,"short count")
eq(rd.call(ro,buf,1,n,0),1,"sequential EOF")
eq(n.unpack("V")[0],0,"EOF zero")
c=ov(16)
eq(rd.call(ro,buf,1,0,c),0,"positioned EOF")
eq(last.call,38,"EOF extended error")
eq(c.unpack("V*")[0,2],[0xc0000011,0],"EOF status")
c=ov(1)
eq(rd.call(ro,buf,2,0,c),1,"positioned read without separate count")
eq(buf.byteslice(0,2),"bX","positioned payload")
eq(c.unpack("V*")[0,2],[0,2],"positioned read status")
eq(tell.call(ro,0,0,1),3,"positioned read updates cursor")
eq(wr.call(h,"!",1,0,ov(bad,bad)),1,"append offset")
eq(tell.call(h,0,0,1),9,"append cursor")
eq(wr.call(h,"B",1,0,ov(12)),1,"write beyond EOF")
eq(size.call(ro,0),13,"live size")
eq(File.open(file,"rb"){|f|f.read},"abXY\0fgh!"+"\0"*3+"B","atomic private file content")
eq(wr.call(ro,"?",1,n,0),0,"reject write")
eq(last.call,5,"access denied")
eq(n.unpack("V")[0],0,"clear count on error")
eq(wr.call(h,"?",2,n,ov(1)),0,"short guest source")
eq(tell.call(h,0,0,1),13,"failed positioned write kept cursor")
eq(open_a.call(file,read,3,0,5,0,0),bad,"truncate needs write")
eq(last.call,87,"truncate access")
newh=open_a.call(file,write,3,0,2,0,0)
raise "overwrite: #{last.call}" if newh==bad
eq(last.call,183,"CREATE_ALWAYS existing")
eq(size.call(ro,0),0,"existing reader sees truncate")
eq(close.call(newh),1,"close newer writer")
eq(close.call(ro),1,"close reader")
eq(close.call(h),1,"close writer")
eq(close.call(h),0,"closed handle")
eq(last.call,6,"closed handle error")
# OPEN_ALWAYS creates a Unicode-named file in the same private namespace.
wide=[0x540d,46,98,105,110,0].pack("v*")
g=open_w.call(wide,write,3,0,4,0,0)
raise "wide create: #{last.call}" if g==bad
eq(last.call,0,"OPEN_ALWAYS created")
eq(wr.call(g,"persist",7,n,0),1,"wide-named write")
eq(flush.call(g),1,"wide-named flush")
eq(close.call(g),1,"wide close")
g=open_a.call([0x96,0xbc,46,98,105,110].pack("C*"),read|write,3,0,5,0,0)
raise "ANSI reopen: #{last.call}" if g==bad
eq(size.call(g,0),0,"TRUNCATE_EXISTING")
eq(close.call(g),1,"ANSI close")
g=open_a.call(file,4,3,0,3,0,0)
raise "append-only open" if g==bad
eq(wr.call(g,"A",1,n,ov(100)),1,"append ignores explicit offset")
eq(wr.call(g,"B",1,n,ov(0)),1,"append ignores rewind")
eq(File.open(file,"rb"){|f|f.read},"AB","append-only content")
eq(api("SetEndOfFile","l").call(g),0,"append-only cannot truncate")
eq(close.call(g),1,"close append")
g=open_a.call(file,write,3,0,5,0,0)
eq(close.call(g),1,"final truncate")

file_reference = []
matrix="create-mode-test.tmp"
File.open(matrix,"wb"){|f| f.write("exists")}
file_reference.each do |disp,rights,expected,remove|
  g=open_a.call(matrix,rights,0,0,disp,0,0)
  if expected==0
    raise "reference open #{disp}/#{rights}: #{last.call}" if g==bad
    can_write=(rights & write)!=0
    eq(wr.call(g,"data",4,n,0),can_write ? 1 : 0,"reference write rights")
    eq(close.call(g),1,"reference close")
  else
    eq(g,bad,"reference failure #{disp}/#{rights}")
    eq(last.call,expected,"reference error #{disp}/#{rights}")
  end
  File.delete(matrix) if remove!=0
end
g=open_a.call(persistent,write,0,0,1,0,0)
eq(wr.call(g,payload,payload.bytesize,n,0),1,"publish non-empty file")
eq(flush.call(g),1,"flush persistent payload")
eq(close.call(g),1,"close persistent file")
File.open("win32-result.txt","wb"){|f|f.write("passed")}
loop { Graphics.update }
