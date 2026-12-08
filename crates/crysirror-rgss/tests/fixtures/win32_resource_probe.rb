# SPDX-License-Identifier: MPL-2.0
# The expectation block defines VERSION_SIZE, FIXED (13 DWORDs), FILE_VERSION
# (key, ANSI text), TRANSLATION and ICON_GROUP_SIZE from an independent parse.
def api(name, args, result="l", dll="kernel32")
  Win32API.new(dll,name,args,result)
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
# RESOURCE_EXPECTATIONS
last=api("GetLastError","")
cmp=api("memcmp","ppl","i","vcruntime140")
find=api("FindResourceA","lll")
r=find.call(0,1,16)
eq(r!=0,true,"version resource")
eq(api("SizeofResource","ll").call(0,r),VERSION_SIZE,"version size")
h=api("LoadResource","ll").call(0,r)
p=api("LockResource","l").call(h)
eq(p,h,"LockResource returns the data")
key="VS_VERSION_INFO".unpack("C*").map{|c| [c,0]}.flatten.pack("C*")
eq(cmp.call(p+6,key,30),0,"VS_VERSION_INFO key")
eq(api("LoadResource","ll").call(0,r),h,"loaded once")
eq(find.call(0,1,99),0,"missing type")
eq(last.call,1813,"type not found")
eq(find.call(0,77,16),0,"missing name")
eq(last.call,1814,"name not found")
g=api("FindResourceA","lpl").call(0,"#1",14)
eq(api("SizeofResource","ll").call(0,g),ICON_GROUP_SIZE,"icon group by #1 name")
handle="\0"*4
size=api("GetFileVersionInfoSizeA","pp","l","version").call("Game.exe",handle)
eq(size,VERSION_SIZE*2+4,"version info size")
block=api("VirtualAlloc","llll").call(0,size,0x3000,4)
eq(api("GetFileVersionInfoA","plll","l","version").call("Game.exe",0,size,block),1,"version info")
q=api("VerQueryValueA","lppp","l","version")
out="\0"*4; len="\0"*4
eq(q.call(block,"\\",out,len),1,"fixed info")
eq(len.unpack("V")[0],52,"VS_FIXEDFILEINFO size")
fixed="\0"*52
api("memcpy","ppl","v","vcruntime140").call(fixed,out.unpack("V")[0],52)
eq(fixed.unpack("V13"),FIXED,"fixed fields")
eq(out.unpack("V")[0]>=block && out.unpack("V")[0]<block+size,true,"fixed info points into the block")
eq(q.call(block,"\\VarFileInfo\\Translation",out,len),1,"translation")
tr="\0"*4
api("memcpy","ppl","v","vcruntime140").call(tr,out.unpack("V")[0],4)
eq(tr.unpack("v2"),TRANSLATION,"translation pair")
if FILE_VERSION
  eq(q.call(block,"\\StringFileInfo\\#{FILE_VERSION[0]}\\FileVersion",out,len),1,"file version string")
  text="\0"*len.unpack("V")[0]
  api("memcpy","ppl","v","vcruntime140").call(text,out.unpack("V")[0],text.size)
  eq(text,FILE_VERSION[1]+"\0","file version text")
end
eq(q.call(block,"\\StringFileInfo\\nope\\x",out,len),0,"missing value")
File.open("win32-result.txt","wb"){|f| f.write("passed")}
loop { Graphics.update }
