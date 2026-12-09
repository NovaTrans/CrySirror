# SPDX-License-Identifier: MPL-2.0
def api(name,args,result="l",dll="kernel32")
  Win32API.new(dll,name,args,result)
end
# Win32API integer results are signed; constants below are written as
# unsigned DWORDs, so integers are compared modulo 2**32.
def dword_of(v)
  v.is_a?(Integer) && v>=-0x80000000 && v<=0xffffffff ? v & 0xffffffff : v
end
def eq(x,y,label)
  x=dword_of(x); y=dword_of(y)
  raise "profile #{label}: #{x.inspect} != #{y.inspect}" unless x==y
end
def w(s)
  (s.unpack("C*")+[0]).pack("v*")
end
a=api("GetPrivateProfileStringA","pppplp")
wide=api("GetPrivateProfileStringW","pppplp")
ai=api("GetPrivateProfileIntA","pplp")
wi=api("GetPrivateProfileIntW","pplp")
write=api("WritePrivateProfileStringA","pppp")
sys=api("WriteProfileStringW","ppp")
sysint=api("GetProfileIntW","ppl","i")
sysget=api("GetProfileStringW","ppppl")
path=".\\qa.ini"
out="?"*80
if File.exist?("win32-result.txt")
  eq(ai.call("Persistent","Score",19,path),231,"persist file across processes")
  eq(sysint.call(w("QA"),w("Score"),23),-3,"persist Win.ini")
  eq(ai.call("Mirrored","Both",99,"routed.ini"),41,"reopen mapped registry value")
  eq(ai.call("Persistent","Score",93,"C:\\Windows\\qa.ini"),18,"reopen Windows profile")
  File.open("profile-reopened.txt","wb"){|f|f.write("passed")}
else
  eq(a.call("Game","Title",nil,out,80,"Game.ini"),13,"bare RGSS Game.ini")
  eq(out.byteslice(0,14),"WinINet probe\0","original title")
  eq(write.call("Game","Custom","saved",".\\Game.ini"),1,"copy on write")
  eq(a.call("Game","Custom",nil,out,80,"Game.ini"),5,"read overlay")
  File.open("qa.ini","wb"){|f|f.write("[Video]\r\n  Volume =  0x2a \r\nTitle='Hello'\r\n;comment=x\r\nabsent\r\nEmpty=\r\n[Next]\r\nCount=-2\r\n")}
  eq(ai.call(" viDeO ","volume",99,path),42,"trimmed case-insensitive hex")
  eq(wi.call(w("Next"),w("Count"),9,w(path)),0xfffffffe,"signed input")
  eq(ai.call("Video","Empty",77,path),77,"empty uses default")
  eq(wide.call(w("video"),w("title"),nil,out,40,w(path)),5,"wide text length")
  eq(out.byteslice(0,12),w("Hello"),"unquote wide")
  out="?"*80
  eq(a.call("Video",nil,nil,out,80,path),19,"key count")
  eq(out.byteslice(0,21),"Volume\0Title\0Empty\0\0?","order and untouched tail")
  eq(a.call(nil,nil,nil,out,80,path),11,"section count")
  eq(out.byteslice(0,12),"Video\0Next\0\0","section names")
  out="?"*80
  eq(a.call("Video",nil,nil,out,10,path),8,"truncated enumeration")
  eq(out.byteslice(0,11),"Volume\0T\0\0?","truncated last key and double NUL")
  eq(a.call("Video","missing","value   ",out,4,path),3,"truncated default")
  eq(out.byteslice(0,4),"val\0","scalar terminator")
  eq(a.call("Video","missing","value   ",out,80,path),5,"trim default")
  eq(a.call("Video","Volume",nil,nil,0,path),0,"zero size")
  short="??"
  eq(a.call("Video","Volume",nil,short,80,path),0,"short Ruby output")
  eq(short,"??","failed output remains unchanged")
  eq(api("GetLastError","").call,998,"short output status")
  open_file=api("CreateFileA","pllplll")
  close_file=api("CloseHandle","l")
  handle=open_file.call(path,0x80000000,1,0,3,0,0)
  eq(write.call("Video","Title","denied",path),0,"sharing conflict")
  eq(api("GetLastError","").call,32,"sharing violation code")
  eq(close_file.call(handle),1,"release exclusive reader")
  handle=open_file.call(path,0x80000000,3,0,3,0,0)
  eq(write.call("vIdEo","Title",nil,path),1,"delete key")
  raw="?"*160
  count="?"*4
  eq(api("ReadFile","lplpp").call(handle,raw,160,count,0),1,"open reader sees publication")
  eq(raw.byteslice(0,count.unpack("V")[0]).include?("Title="),false,"open reader sees deleted key")
  eq(close_file.call(handle),1,"release shared reader")
  eq(a.call("video","Title","gone",out,80,path),4,"deleted")
  eq(write.call("Next",nil,nil,path),1,"delete section")
  eq(wi.call(w("NEXT"),w("Count"),89,w(path)),89,"section deleted")
  eq(write.call("Persistent","Score","231",path),1,"write numeric")
  eq(write.call(nil,nil,nil,path),0,"flush")
  eq(write.call("Denied","K","V",".\\no-such-parent\\bad.ini"),0,"missing parent")
  eq(ai.call("Persistent","Score",93,"qa.ini"),93,"bare filename Windows dir")
  eq(write.call("Persistent","Score","18","qa.ini"),1,"Windows directory")
  eq(ai.call("Persistent","Score",93,"C:\\WINDOWS\\QA.INI"),18,"absolute aliases private Windows dir")
  eq(sys.call(w("QA"),w("Score"),w("-3")),1,"write Win.ini")
  eq(sysget.call(w("QA"),w("Score"),nil,out,40),2,"read Win.ini")
  eq(out.byteslice(0,6),w("-3"),"system string")
  eq(sysint.call(w("QA"),w("Score"),23),-3,"system signed result")
  profile_reference = []
  profile_reference.each do |sect,key,val,file,fallback,expected|
    eq(write.call(sect,key,val,file),1,"reference setup") if val
    eq(ai.call(sect,key,fallback,file),expected,"reference integer A")
    eq(wi.call(sect && w(sect),key && w(key),fallback,file && w(file)),expected,"reference integer W")
  end
  # Mapping lookup is by the INI basename, including from a different directory.
  create=api("RegCreateKeyA","lpp","l","advapi32")
  set=api("RegSetValueExA","lpllpl","l","advapi32")
  query=api("RegQueryValueExA","lppppp","l","advapi32")
  close=api("RegCloseKey","l","l","advapi32")
  pointer="?"*4
  eq(create.call(0x80000002,"Software\\Microsoft\\Windows NT\\CurrentVersion\\IniFileMapping\\routed.ini",pointer),0,"create INI mapping")
  map=pointer.unpack("V")[0]
  route="@USR:Software\\ProfileProbe"+"\0"
  eq(set.call(map,"Config",0,1,route,route.bytesize),0,"map section to HKCU")
  eq(write.call("Config","Scale","65","C:\\fake\\routed.ini"),1,"mapped write bypasses disk")
  eq(create.call(0x80000001,"Software\\ProfileProbe",pointer),0,"open destination registry key")
  dest=pointer.unpack("V")[0]
  sz=[80].pack("V")
  eq(query.call(dest,"scale",0,nil,out,sz),0,"read written registry value")
  eq(out.byteslice(0,3),"65\0","registry bytes")
  eq(set.call(dest,"Scale",0,1,"37\0",3),0,"change registry externally")
  eq(ai.call("Config","Scale",9,"routed.ini"),37,"read live registry value")
  eq(write.call("Config","Scale",nil,"routed.ini"),1,"delete mapped value")
  eq(query.call(dest,"Scale",0,nil,out,sz),2,"mapped deletion observable")
  eq(write.call("Other","Score","23",".\\routed.ini"),1,"ordinary section same file")
  eq(ai.call("Other","Score",0,".\\routed.ini"),23,"unmapped fallback")
  mirror="!SYS:ProfileProbeMachine"+"\0"
  eq(set.call(map,"Mirrored",0,1,mirror,mirror.bytesize),0,"dual write configuration")
  eq(write.call("Mirrored","Both","41",".\\routed.ini"),1,"dual write")
  eq(File.open("routed.ini","rb"){|f|f.read}.include?("Both=41"),true,"on-disk mirror")
  eq(create.call(0x80000002,"Software\\ProfileProbeMachine",pointer),0,"mapped machine destination")
  machine=pointer.unpack("V")[0]
  sz=[80].pack("V")
  eq(query.call(machine,"Both",0,nil,out,sz),0,"machine mirror")
  eq(out.byteslice(0,3),"41\0","machine bytes")
  eq(write.call("Mirrored","Both","new",".\\missing-dir\\routed.ini"),0,"dual write rollback")
  eq(ai.call("Mirrored","Both",99,"routed.ini"),41,"old registry value restored")
  eq(close.call(machine)+close.call(dest)+close.call(map),0,"release registry handles")
  # A entry updates a UTF-16LE profile in place. The W call writes unaligned
  # x86 guest memory rather than a Ruby String.
  File.open("wide.ini","wb"){|f|f.write([0xfeff].pack("v")+w("[Sect]\r\nPlace=old\r\n").byteslice(0,38))}
  val=[0x92,0x6c].pack("C*")
  eq(write.call("Sect","Place",val,".\\wide.ini"),1,"CP932 write to UTF16LE")
  addr=api("VirtualAlloc","llll").call(0,4096,0x3000,4)
  eq(wide.call(w("Sect"),w("Place"),nil,addr+1,8,w(".\\wide.ini")),1,"guest pointer")
  eq(api("memcmp","ppl","i","vcruntime140").call(addr+1,[0x5024,0].pack("v*"),4),0,"wide Japanese value")
  eq(api("VirtualFree","lll").call(addr,0,0x8000),1,"release")
  File.open("win32-result.txt","wb"){|f|f.write("passed")}
end
loop {Graphics.update}
