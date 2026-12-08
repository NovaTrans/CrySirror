# SPDX-License-Identifier: MPL-2.0
def reg(name,args)
  Win32API.new("ADVAPI32.DLL",name,args,"l")
end
# Win32API integer results are signed; constants below are written as
# unsigned DWORDs, so integers are compared modulo 2**32.
def dword_of(v)
  v.is_a?(Integer) && v>=-0x80000000 && v<=0xffffffff ? v & 0xffffffff : v
end
def eq(actual,want,label)
  actual=dword_of(actual); want=dword_of(want)
  raise "registry #{label}: expected #{want.inspect}, got #{actual.inspect}" unless actual==want
end
def word(x)
  [x].pack("V")
end
def number(s)
  s.unpack("V")[0]
end
def wide_ascii(s)
  (s.unpack("C*")+[0]).pack("v*")
end
hkcu=0x80000001
key="SOFTWARE\\CrySirror\\Probe"
h="hhhhTAIL"
disp="!!!!TAIL"
size=word(0)
ty=word(0)
none=0
read=0x20019
rw=0xf003f
create=reg("RegCreateKey","lpp")
create_a=reg("RegCreateKeyExA","lplpllppp")
create_w=reg("RegCreateKeyExW","lplpllppp")
open_key=reg("RegOpenKeyA","lpp")
open_ex=reg("RegOpenKeyExA","lpllp")
set_a=reg("RegSetValueExA","lpllpl")
set_w=reg("RegSetValueExW","lpllpl")
query_a=reg("RegQueryValueEx","lppppp")
query_w=reg("RegQueryValueExW","lppppp")
close=reg("RegCloseKey","l")
last=Win32API.new("kernel32","GetLastError","","l")
Win32API.new("kernel32","SetLastError","l","v").call(7654)
if File.exist?("win32-result.txt")
  eq(open_ex.call(hkcu,key.downcase,0,read,h),0,"reopen persistent key")
  persisted=number(h)
  out="?"*12
  size=word(12)
  eq(query_a.call(persisted,"blob",0,ty,out,size),0,"reopen binary")
  eq(out.unpack("C*"),[0,255,1,42]+[63]*8,"persistent binary bytes")
  eq(query_a.call(persisted,nil,0,ty,out,size=word(12)),0,"default after restart")
  eq(number(out),0xfedcba98,"persistent DWORD")
  eq(open_key.call(hkcu,key+"\\Transient",h),2,"volatile key cleared")
  eq(close.call(persisted),0,"close reopened")
  File.open("registry-reopened.txt","wb"){|f|f.write("passed")}
else
  eq(open_key.call(hkcu,key,h),2,"missing key")
  eq(create_a.call(hkcu,key,0,0,0,rw,0,h,disp),0,"create A")
  eq(number(disp),1,"created")
  eq(h.byteslice(4,4),"TAIL","handle footprint")
  main=number(h)
  eq(create_w.call(hkcu,wide_ascii(key.downcase),0,wide_ascii("Class"),0,rw,0,h,disp),0,"open via W")
  eq(number(disp),2,"existing")
  eq(close.call(number(h)),0,"close second handle")
  eq(create.call(main,"Sub",h),0,"create relative")
  eq(close.call(number(h)),0,"close relative")
  eq(open_key.call(main,"sub",h),0,"open relative")
  eq(close.call(number(h)),0,"close opened handle")
  eq(create_a.call(main,"Transient",0,0,1,rw,0,h,disp),0,"volatile key")
  volatile=number(h)
  eq(create.call(volatile,"Child",h),1021,"persistent under volatile")
  eq(set_a.call(volatile,"counter",0,4,word(1234),4),0,"set volatile")
  eq(query_a.call(volatile,"counter",0,ty,out="?"*4,size=word(4)),0,"read volatile")
  eq(number(out),1234,"volatile value")
  eq(close.call(volatile),0,"close volatile")
  eq(set_a.call(main,nil,0,4,word(0xfedcba98),4),0,"default DWORD")
  japanese=[0x82,0xa0,0,0x82,0xa2,0,0].pack("C*")
  eq(set_a.call(main,"multi",0,7,japanese,japanese.bytesize),0,"multistring A")
  eq(query_w.call(main,wide_ascii("MULTI"),0,ty,0,size),0,"W size only")
  eq([number(ty),number(size)],[7,10],"UTF16 units")
  out="?"*12
  eq(query_w.call(main,wide_ascii("multi"),0,ty,out,size=word(2)),234,"more data")
  eq(out,"?"*12,"unchanged short output")
  eq(number(size),10,"needed size")
  eq(query_w.call(main,wide_ascii("multi"),0,ty,out,size),0,"W retry")
  eq(out.byteslice(0,10).unpack("v*"),[0x3042,0,0x3044,0,0],"embedded terminators")
  eq(out.byteslice(10,2),"??","W output tail")
  eq(set_w.call(main,wide_ascii("MULTI"),0,1,[0x3042,0].pack("v*"),4),0,"set W")
  eq(query_a.call(main,"multi",0,ty,out,size=word(12)),0,"A query")
  eq(out.byteslice(0,3).unpack("C*"),[0x82,0xa0,0],"CP932")
  eq(set_a.call(main,"string",0,1,"abc",3),0,"A omitted terminator count")
  eq(query_w.call(main,wide_ascii("string"),0,ty,0,size),0,"query stored size")
  eq(number(size),8,"terminator counted on set")
  eq(set_w.call(main,wide_ascii("string"),0,1,[65,66,0,88].pack("v*"),4),0,"W omitted terminator count")
  eq(query_a.call(main,"string",0,ty,out="?"*5,size=word(5)),0,"convert W with terminator")
  eq([out.unpack("C*"),number(size)],[[65,66,0,63,63],3],"stored W terminator")
  eq(set_a.call(main,"string",0,1,"ABCX",3),0,"store without terminator")
  eq(query_a.call(main,"string",0,ty,out="?"*5,size=word(3)),0,"exact query")
  eq([out,number(size)],["ABC??",3],"exact output")
  eq(query_a.call(main,"string",0,ty,out,size=word(4)),0,"larger query")
  eq([out.unpack("C*"),number(size)],[[65,66,67,0,63],3],"extra terminator outside reported size")
  eq(query_w.call(main,wide_ascii("string"),0,ty,out="?"*10,size=word(8)),0,"larger W query")
  eq([out.unpack("v*"),number(size)],[[65,66,67,0,0x3f3f],6],"extra wide terminator")
  eq(set_a.call(main,"Blob",0,3,[0,255,1,42].pack("C*"),4),0,"binary")
  eq(open_ex.call(hkcu,key,0,read,h),0,"open read")
  eq(set_a.call(number(h),nil,0,4,word(42),4),5,"read-only access")
  eq(close.call(number(h)),0,"close read")
  eq(close.call(number(h)),6,"stale handle")
  eq(last.call,7654,"registry returns status directly")
  machine=0x80000002
  classes=0x80000000
  users=0x80000003
  config=0x80000005
  # A merged container keeps nonduplicate machine children; a duplicate
  # ordinary child under CLSID hides the machine-only descendants.
  eq(create.call(machine,"Software\\Classes\\CLSID\\m",h),0,"machine-only class")
  eq(close.call(number(h)),0,"close machine-only")
  eq(create.call(machine,"Software\\Classes\\CLSID\\shared\\machine-only",h),0,"machine duplicate")
  eq(close.call(number(h)),0,"close duplicate")
  eq(create.call(hkcu,"Software\\Classes\\CLSID\\shared",h),0,"user duplicate")
  eq(set_a.call(number(h),"owner",0,4,word(123),4),0,"user value")
  eq(close.call(number(h)),0,"close duplicate user")
  eq(open_key.call(classes,"CLSID\\m",h),0,"merged machine child")
  eq(close.call(number(h)),0,"close merged machine")
  eq(open_key.call(classes,"CLSID\\shared\\machine-only",h),2,"shadowed machine descendant")
  eq(open_key.call(classes,"CLSID\\shared",h),0,"merged user child")
  merged=number(h)
  eq(query_a.call(merged,"owner",0,ty,out=word(0),size=word(4)),0,"class precedence")
  eq(number(out),123,"user wins")
  eq(set_a.call(merged,"owner",0,4,word(567),4),0,"per-user write route")
  eq(close.call(merged),0,"close merged user")
  eq(open_key.call(hkcu,"Software\\Classes\\CLSID\\shared",h),0,"open physical user class")
  eq(query_a.call(number(h),"owner",0,ty,out,size=word(4)),0,"physical write readback")
  eq(number(out),567,"physical user value")
  eq(close.call(number(h)),0,"close physical user")
  eq(create.call(classes,"only-via-hkcr",h),0,"new machine class")
  eq(close.call(number(h)),0,"close new")
  eq(open_key.call(machine,"Software\\Classes\\only-via-hkcr",h),0,"HKCR creates machine keys")
  eq(close.call(number(h)),0,"close machine key")
  eq(create.call(config,"Device",h),0,"current config")
  eq(close.call(number(h)),0,"close config")
  eq(open_key.call(machine,"system\\currentcontrolset\\hardware profiles\\current\\device",h),0,"configuration alias")
  eq(close.call(number(h)),0,"close config alias")
  eq(open_key.call(users,".Default\\"+key,h),0,"current user default-profile alias")
  eq(close.call(number(h)),0,"close user profile")
  eq(close.call(main),0,"close main")
  eq(close.call(hkcu),0,"close predefined")
  File.open("win32-result.txt","wb"){|f|f.write("passed")}
end
loop {Graphics.update}
