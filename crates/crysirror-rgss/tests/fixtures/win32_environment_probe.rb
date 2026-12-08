# SPDX-License-Identifier: MPL-2.0
def api(n,args,result="l")
  Win32API.new("kernel32",n,args,result)
end
# Win32API integer results are signed; constants below are written as
# unsigned DWORDs, so integers are compared modulo 2**32.
def dword_of(v)
  v.is_a?(Integer) && v>=-0x80000000 && v<=0xffffffff ? v & 0xffffffff : v
end
def equal(actual,expected,label)
  actual=dword_of(actual); expected=dword_of(expected)
  raise "#{label}: #{actual.inspect} expected #{expected.inspect}" unless actual==expected
end
def wide_ascii(s); (s.unpack("C*")+[0]).pack("v*"); end
get=api("GetEnvironmentVariableA","ppl")
setw=api("SetEnvironmentVariableW","pp")
getw=api("GetEnvironmentVariableW","ppl")
set=api("SetEnvironmentVariableA","pp")
all=api("GetEnvironmentStrings","")
allw=api("GetEnvironmentStringsW","")
free=api("FreeEnvironmentStringsA","p")
freew=api("FreeEnvironmentStringsW","l")
last=api("GetLastError","")
mark=api("SetLastError","l","v")
cmp=Win32API.new("vcruntime140","memcmp","ppl","i")
# Attach the dynamic CRT after creating one ordinary and one hidden variable.
set.call("BeforeCRT","first")
set.call("=D:","D:\\room")
copy=Win32API.new("ucrtbase","memcpy","ppl","l")
set.call("BeforeCRT","second")
set.call("=D:",nil)
address=Win32API.new("UCRTBASE.DLL","__p__environ","","l")
initial=Win32API.new("ucrtbase","_get_initial_narrow_environment","","l")
init=Win32API.new("ucrtbase","_initialize_narrow_environment","","i")
peek=Win32API.new("vcruntime140","memcpy","ppl","v")
buf="?"*4
cell=address.call
array=initial.call
raise "CRT attach pointers" if cell==0 || array==0 || cell==array
read_word=lambda {|p| peek.call(buf,p,4); buf.unpack("V")[0]}
equal(read_word.call(cell),array,"current and initial environ pointers")
entry=read_word.call(array)
equal(cmp.call(entry,"BeforeCRT=first\0",16),0,"CRT copied value on DLL attach")
entry=read_word.call(array+4)
equal(cmp.call(entry,"LOCALAPPDATA=LocalAppData\0",26),0,"CRT skipped hidden drive entry")
equal(read_word.call(array+8),0,"CRT null sentinel")
copy.call(cell,[array+4].pack("V"),4)
equal(init.call,0,"initialize already populated")
equal(read_word.call(cell),array+4,"current global is writable")
equal(initial.call,array,"initial vector stays stable")
copy.call(cell,[0].pack("V"),4)
equal(init.call,0,"reinitialize cleared current vector")
next_array=initial.call
raise "CRT reused live initial vector" if next_array==array
equal(read_word.call(cell),next_array,"new initial and current pointers")
entry=read_word.call(next_array)
equal(cmp.call(entry,"BeforeCRT=second\0",17),0,"explicit reinitialize sees OS changes")
equal(address.call,cell,"stable writable char***")
set.call("BeforeCRT",nil)
app=ENV["localappdata"]
equal(app,"LocalAppData","default directory")
equal(FileTest.directory?(app),true,"scoped default is usable")
equal(ENV["HOME"],nil,"private guest environment")
# The RGSS return value is a frozen copy and is visible to both Win32 forms.
str="old"
ENV["Mixed"]=str
str[0,1]="X"
equal(ENV["mixed"],"old","Ruby copy ownership")
equal(ENV["mixed"].frozen?,true,"Ruby frozen getter")
copybuf="?"*18+"TAIL"
mark.call(7654)
equal(get.call("MIXED",0,0),4,"required bytes")
equal(get.call("mixed",copybuf,3),4,"short query")
equal(copybuf,"?"*18+"TAIL","short buffer untouched")
equal(getw.call(wide_ascii("mixed"),copybuf,4),3,"Ruby input through W")
equal(copybuf.byteslice(0,8),wide_ascii("old"),"UTF16 data")
equal(last.call,7654,"successful reads preserve last error")
# Capture independent old versions before and after replacement.
p=all.call
q=allw.call
raise "environment pointers" if p==0 || q==0 || p==q
old="LOCALAPPDATA=LocalAppData\0Mixed=old\0\0"
equal(cmp.call(p,old,old.bytesize),0,"sorted OEM block")
oldw=old.unpack("C*").pack("v*")
equal(cmp.call(q,oldw,oldw.bytesize),0,"wide block")
equal(set.call("mIXEd","new"),1,"native overwrite")
equal(ENV["Mixed"],"new","Ruby sees native update")
equal(cmp.call(p,old,old.bytesize),0,"old block retained")
equal(freew.call(q),1,"wide release")
equal(free.call(p),1,"narrow release")
equal(free.call(p),0,"double release")
# Cross A/W behavior from the Japanese Windows reference case.
name=[0x540d,0x524d,0].pack("v*")
name_a=[0x96,0xbc,0x91,0x4f].pack("C*")
value=[0x5024,0].pack("v*")
value_a=[0x92,0x6c].pack("C*")
equal(setw.call(name,value),1,"Japanese W set")
equal(get.call(name_a,0,0),3,"A reports CP932 byte count")
equal(get.call(name_a,copybuf,3),2,"A copies both bytes")
equal(copybuf.byteslice(0,3),value_a+"\0","CP932 data")
equal(set.call(name_a,value_a),1,"Japanese A set")
equal(getw.call(name,0,0),2,"W reports UTF16 unit count")
equal(getw.call(name,copybuf,2),1,"W returns one unit")
equal(copybuf.byteslice(0,4),value,"converted wide value")
# Verify substitution, best-fit, UTF16 preservation and short buffer retry.
encoded=[0xe9,0xa5,0x2603,0xd800,0].pack("v*")
equal(setw.call(wide_ascii("Fit"),encoded),1,"set arbitrary UTF16")
equal(get.call("fit",copybuf,5),4,"ANSI best fit length")
equal(copybuf.byteslice(0,5),[101,92,63,63,0].pack("C*"),"ANSI best fit values")
equal(getw.call(wide_ascii("FIT"),copybuf,5),4,"W copy")
equal(copybuf.byteslice(0,10),encoded,"preserve unpaired surrogate")
# Numeric source and output pointers, crossing a page boundary.
va=api("VirtualAlloc","llll")
vf=api("VirtualFree","lll")
protect=api("VirtualProtect","lllp")
base=va.call(0,8192,0x3000,4)
key=base+4095
copy.call(key,wide_ascii("ptr"),8)
ptr=base+100
copy.call(ptr,wide_ascii("guest"),12)
equal(setw.call(key,ptr),1,"address inputs")
equal(protect.call(ptr,8,2,base+4500),1,"read-only output")
equal(getw.call(key,ptr,20),0,"reject inaccessible output")
equal(last.call,87,"output error")
equal(protect.call(ptr,8,4,base+4500),1,"restore output")
equal(getw.call(key,ptr,6),5,"retry pointer read")
equal(cmp.call(ptr,wide_ascii("guest"),12),0,"guest output bytes")
equal(vf.call(base,0,0x8000),1,"release pages")
equal(set.call("Empty",""),1,"empty value")
mark.call(2468)
equal(get.call("Empty",0,0),1,"size of empty value")
equal(get.call("Empty",copybuf,1),0,"empty string length")
equal(copybuf.byteslice(0,1),"\0","empty string terminator")
equal(last.call,2468,"empty value distinct from missing")
equal(ENV.delete("empty"),"","Ruby delete sees empty")
equal(getw.call(wide_ascii("empty"),0,0),0,"deleted variable")
equal(last.call,203,"missing last error")
equal(set.call("bad=name","x"),0,"invalid name")
equal(last.call,87,"invalid name error")
equal(set.call("=D:","D:\\room"),1,"per-drive entry")
a=api("GetEnvironmentStringsA","").call
prefix="=D:=D:\\room\0"
equal(cmp.call(a,prefix,prefix.bytesize),0,"drive entry first")
equal(free.call(a),1,"release alias block")
equal(set.call("=D:",0),1,"delete drive state")
equal(ENV.delete("missing"){|s| s},"missing","Ruby missing deletion block")
ENV["raw"]=[255,128,1].pack("C*")
equal(ENV["RAW"].unpack("C*"),[255,128,1],"exact Ruby bytes")
ENV["raw"]=nil
equal(setw.call(wide_ascii("mIXEd"),nil),1,"delete W")
equal(ENV["MIXED"],nil,"Ruby sees W deletion")
ENV.delete("LOCALAPPDATA")
set.call(name_a,nil)
set.call("fit",nil)
set.call("ptr",nil)
p=all.call
q=allw.call
equal(cmp.call(p,"\0\0",2),0,"empty narrow block")
equal(cmp.call(q,"\0"*4,4),0,"empty wide block")
equal(free.call(p),1,"free empty A")
equal(freew.call(q),1,"free empty W")
File.open("win32-result.txt","wb"){|f|f.write("passed")}
loop { Graphics.update }
