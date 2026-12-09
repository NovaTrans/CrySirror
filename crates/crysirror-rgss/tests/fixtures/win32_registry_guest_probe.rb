# SPDX-License-Identifier: MPL-2.0
def api(name,args,dll="advapi32",ret="l")
  Win32API.new(dll,name,args,ret)
end
# Win32API integer results are signed; constants below are written as
# unsigned DWORDs, so integers are compared modulo 2**32.
def dword_of(v)
  v.is_a?(Integer) && v>=-0x80000000 && v<=0xffffffff ? v & 0xffffffff : v
end
def eq(actual,want,label)
  actual=dword_of(actual); want=dword_of(want)
  raise "registry pointer #{label}: #{actual.inspect} expected #{want.inspect}" unless actual==want
end
hkcu=0x80000001
access=0xf003f
base=api("VirtualAlloc","llll","kernel32").call(0,3*4096,0x3000,4)
raise "alloc" if base==0
copy=api("memcpy","ppl","ucrtbase","l")
back=api("memcpy","ppl","ucrtbase","v")
cmp=api("memcmp","ppl","vcruntime140","i")
protect=api("VirtualProtect","lllp","kernel32")
word=lambda {|a| s="????";back.call(s,a,4);s.unpack("V")[0]}
put_word=lambda {|a,n|copy.call(a,[n].pack("V"),4)}
ascii=lambda {|a,s|copy.call(a,s+"\0",s.bytesize+1)}
wide=lambda {|a,s| w=(s.unpack("C*")+[0]).pack("v*"); copy.call(a,w,w.bytesize)}
path="SOFTWARE\\CrySirror\\Pointers"
name="Gallery"
narrow_key=ascii.call(base,path)
wide_key=wide.call(base+256,path)
a_name=ascii.call(base+512,name)
w_name=wide.call(base+768,name)
sa=base+1024
copy.call(sa,[12,0,0].pack("V3"),12)
id=base+1200
action=id+8
ty=id+16
size=id+24
raw=base+4095
out=base+8192
open_ex=api("RegOpenKeyExA","lpllp")
open_a=api("RegOpenKeyA","lpp")
create=api("RegCreateKeyA","lpp")
create_ex=api("RegCreateKeyExA","lplpllppp")
create_w=api("RegCreateKeyExW","lplpllppp")
set_a=api("RegSetValueExA","lpllpl")
set_w=api("RegSetValueExW","lpllpl")
get_a=api("RegQueryValueExA","lppppp")
get_w=api("RegQueryValueExW","lppppp")
close=api("RegCloseKey","l")
last=api("GetLastError","","kernel32")
api("SetLastError","l","kernel32","v").call(9876)
if File.exist?("win32-result.txt")
  eq(open_ex.call(hkcu,narrow_key,0,0x20019,id),0,"open persisted")
  h=word.call(id)
  put_word.call(size,8)
  eq(get_w.call(h,w_name,0,ty,out,size),0,"persisted W data")
  eq(word.call(size),4,"persisted length")
  eq(word.call(ty),1,"persisted type")
  eq(cmp.call(out,[0x3044,0].pack("v*"),4),0,"persisted bytes")
  eq(close.call(h),0,"close persisted")
  marker="registry-reopened.txt"
else
  eq(create_w.call(hkcu,wide_key,0,wide.call(base+1536,"Artwork"),0,access,sa,id,action),0,"create W")
  h=word.call(id)
  eq(word.call(action),1,"new disposition")
  eq(create_ex.call(hkcu,narrow_key,0,0,0,access,sa,id,action),0,"create A existing")
  eq(word.call(action),2,"existing disposition")
  eq(close.call(word.call(id)),0,"close A handle")
  sub=ascii.call(base+1536,"child")
  eq(create.call(h,sub,id),0,"relative key")
  eq(close.call(word.call(id)),0,"close child")
  eq(open_a.call(h,sub,id),0,"open relative")
  eq(close.call(word.call(id)),0,"close open child")
  copy.call(raw,[0x82,0xa0,0,70].pack("C*"),4)
  eq(set_a.call(h,a_name,0,1,raw,2),0,"set counted CP932 crossing page")
  put_word.call(size,0)
  eq(get_w.call(h,w_name,0,ty,0,size),0,"W size query")
  eq(word.call(size),4,"optional terminator included")
  put_word.call(size,2)
  copy.call(out,"????TAIL",8)
  eq(get_w.call(h,w_name,0,ty,out,size),234,"undersized query")
  eq(word.call(size),4,"required size after short output")
  eq(cmp.call(out,"????TAIL",8),0,"short buffer untouched")
  eq(protect.call(out,4096,2,base+1560),1,"protect output")
  eq(get_w.call(h,w_name,0,ty,out,size),87,"reject read-only")
  eq(protect.call(out,4096,4,base+1560),1,"restore output")
  eq(get_w.call(h,w_name,0,ty,out,size),0,"retry query")
  eq(cmp.call(out,[0x3042,0].pack("v*")+"TAIL",8),0,"wide output and canary")
  copy.call(raw,[0x3044,0].pack("v*"),4)
  eq(set_w.call(h,w_name,0,1,raw,4),0,"set unaligned W data")
  put_word.call(size,8)
  eq(get_a.call(h,a_name,0,ty,out,size),0,"narrow result")
  eq(word.call(size),3,"CP932 byte count")
  eq(cmp.call(out,[0x82,0xa2,0].pack("C*"),3),0,"converted Japanese")
  eq(set_w.call(h,w_name,0,1,base+3*4096-1,4),87,"data crossing unmapped memory")
  eq(get_a.call(h,a_name,0,ty,out,size),0,"old value survives bad write")
  eq(cmp.call(out,[0x82,0xa2,0].pack("C*"),3),0,"unchanged after rejection")
  eq(close.call(h),0,"close original")
  marker="win32-result.txt"
end
eq(last.call,9876,"LSTATUS leaves last error untouched")
eq(api("VirtualFree","lll","kernel32").call(base,0,0x8000),1,"release")
File.open(marker,"wb"){|f|f.write("passed")}
loop {Graphics.update}
