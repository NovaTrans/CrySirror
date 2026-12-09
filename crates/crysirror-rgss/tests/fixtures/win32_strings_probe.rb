# SPDX-License-Identifier: MPL-2.0
def api(n,a,r="l",lib="kernel32")
  Win32API.new(lib,n,a,r)
end
# Win32API integer results are signed; constants below are written as
# unsigned DWORDs, so integers are compared modulo 2**32.
def dword_of(v)
  v.is_a?(Integer) && v>=-0x80000000 && v<=0xffffffff ? v & 0xffffffff : v
end
def eq(x,y,why)
  x=dword_of(x); y=dword_of(y)
  raise "#{why}: #{x.inspect} expected #{y.inspect}" unless x==y
end
p=api("VirtualAlloc","llll").call(0,8192,0x3000,4)
raise "alloc failed" if p==0
copy=api("lstrcpyA","pp")
wide=api("lstrcpyW","pp")
cat=api("lstrcatA","pp")
limited=api("lstrcpynA","ppl")
cmp=api("memcmp","ppl","i","vcruntime140")
bytes=api("memcpy","ppl","l","ucrtbase")
set=api("SetLastError","l","v")
err=api("GetLastError","")
src=[0x82,0xa0,0x83,0x5c,0,42].pack("C*")
eq(copy.call(p,src),p,"ANSI copy pointer")
eq(cmp.call(p,src,5),0,"CP932 copied byte for byte")
eq(cat.call(p,"AB"),p,"concatenation pointer")
eq(cmp.call(p,src.byteslice(0,4)+"AB\0",7),0,"append to existing prefix")
eq(copy.call(p+1,p),p+1,"overlap right")
eq(cmp.call(p+1,src.byteslice(0,4)+"AB\0",7),0,"overlap content")
s="f"*4300
copy.call(p,s)
copy.call(p+5,p)
eq(cmp.call(p+5,s+"\0",4301),0,"overlap crosses scratch block")
copy.call(p,p+5)
eq(cmp.call(p,s+"\0",4301),0,"overlap left")
out="?????TAIL"
eq(api("lstrcatA","pp","p").call(api("lstrcpyA","pp","p").call(out,"ab")+"\0??","c"),"abc","pointer result copied")
eq(out,"ab\0??TAIL","preserve tail")
eq(api("lstrcpyA","pp","v").call(out,src),0,"discard result")
eq(out,src.byteslice(0,5)+"TAIL","raw ANSI source")
w=[0x3042,0xd800,0x20,0,0x7777].pack("v*")
eq(wide.call(p+4095,w),p+4095,"odd wide destination")
eq(cmp.call(p+4095,w,8),0,"preserve isolated surrogate and zero word")
eq(api("lstrcpyW","pp","p").call(p+53,[65,66,0].pack("v*")),"A","Ruby P reads narrow NUL")
bytes.call(p+8191,"z",1)
eq(limited.call(p,p+8191,2),p,"truncate immediately before inaccessible page")
eq(cmp.call(p,"z\0",2),0,"truncation writes terminator")
eq(limited.call(p,0,1),p,"capacity one does not dereference source")
eq(cmp.call(p,"\0",1),0,"capacity one writes NUL")
bytes.call(p,"S",1)
set.call(12345)
eq(limited.call(p,0,0),p,"zero capacity")
eq(cmp.call(p,"S",1),0,"zero capacity preserves output")
eq(err.call,12345,"zero capacity preserves last error")
eq(limited.call(p,"abc",-1),p,"negative capacity")
eq(cmp.call(p,"abc\0",4),0,"unsigned count")
eq(api("lstrcpynA","ppl","p").call(out,src,2).unpack("C*"),[130],"truncated multibyte bytes")
eq(limited.call(p+8191,"abc",4),0,"short destination")
eq(err.call,87,"fault last error")
eq(cmp.call(p+8191,"a",1),0,"bounded copy before fault")
eq(wide.call(0,w),0,"null wide destination")
eq(copy.call(p,0),0,"null source")
begin
  api("lstrcpyA","pp","p").call(0,"abc")
  raise "null P conversion succeeded"
rescue ArgumentError
end
remove=api("PathRemoveFileSpecA","p","l","shlwapi")
jp=[0x83,0x5c].pack("C*")
[["","",0],["title","",1],["C:","C:",0],["C:\\","C:\\",0],
 ["C:\\Art\\file","C:\\Art",1],["C:/dir/file","C:",1],["\\\\host\\share\\file","\\\\host\\share",1],
 ["dir\\\\child","dir",1],["dir/"+jp+"\\leaf","dir/"+jp,1],[jp,"",1]].each do |before,after,changed|
  bytes.call(p,before+"\0Z",before.bytesize+2)
  eq(remove.call(p),changed,"remove #{before.inspect}")
  eq(cmp.call(p,after+"\0",after.bytesize+1),0,"prefix #{before.inspect}")
  eq(cmp.call(p+before.bytesize+1,"Z",1),0,"path canary")
end
out="D:\\Art\\frame.png\0TAIL"
eq(remove.call(out),1,"mutable Ruby path")
eq(out,"D:\\Art\0frame.png\0TAIL","change only the separator")
# PATH_REFERENCE
eq(remove.call(0),0,"null path")
eq(api("VirtualFree","lll").call(p,0,0x8000),1,"release")
File.open("win32-result.txt","wb"){|f| f.write("passed")}
loop {Graphics.update}
