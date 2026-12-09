# SPDX-License-Identifier: MPL-2.0
def check(test,label)
  raise "WinINet probe: #{label}" unless test
end
def internet(name,shape)
  Win32API.new("WinInet.DLL",name,shape,"l")
end
find=Win32API.new("USER32","FindWindowA","pp","l")
check(find.call("RGSS Player","WinINet probe")==1 && find.call("Other","WinINet probe")==0,"window lookup")
keys=Win32API.new("user32","GetAsyncKeyState","i","i")
check(keys.call(65)==0,"initial keyboard state")
ini=Win32API.new("kernel32","GetPrivateProfileStringA","pppplp","l")
title="?"*32
check(ini.call("Game","Title","",title,32,"Game.ini")==13 && title.byteslice(0,14)=="WinINet probe\0","INI buffer")
last=Win32API.new("kernel32","GetLastError","","l")
open_session=internet("InternetOpenA","plppl")
connect=internet("InternetConnectA","lplpplll")
open_url=internet("InternetOpenUrl","lppllp")
query=internet("HttpQueryInfo","llppp")
read=internet("InternetReadFile","lplp")
close=internet("InternetCloseHandle","l")
s=open_session.call("RGSS probe",1,nil,0,0)
c=connect.call(s,"127.0.0.1",80,nil,nil,3,1,0)
check(s!=0 && c!=0,"open handles")
r=open_url.call(s,"PROBE_URL","X-Probe: yes\r\n",-1,0x20000000,0)
if PROBE_ALLOWED
  check(r!=0,"open request #{last.call}")
  len=[0].pack("V")
  idx=[0].pack("V")
  check(query.call(r,5,nil,len,idx)==0 && last.call==122 && len.unpack("V")[0]==2,"sizing")
  buf="????"
  check(query.call(r,5,buf,len,idx)==1 && buf=="5\0??" && idx.unpack("V")[0]==1,"length")
  check(len.unpack("V")[0]==1,"output length")
  read_count=[99].pack("V")
  check(read.call(r,buf,8,read_count)==0 && last.call==87 && read_count.unpack("V")[0]==0,"short buffer")
  check(read.call(r,buf,2,read_count)==1 && buf.unpack("C*")==[65,0,63,63],"prefix read")
  check(read_count.unpack("V")[0]==2,"read count")
  check(read.call(r,buf,4,read_count)==1 && buf.unpack("C*")==[255,66,67,63],"binary tail")
  check(read.call(r,buf,4,read_count)==1 && read_count.unpack("V")[0]==0,"EOF")
  check(close.call(r)==1 && close.call(r)==0 && last.call==6,"close twice")
else
  check(r==0 && last.call==5,"denied origin #{last.call}")
end
check(close.call(s)==1 && close.call(c)==0 && last.call==6,"session invalidates its children")
File.open("win32-result.txt","wb"){|f| check((f << "passed").equal?(f),"IO return value")}
loop { Graphics.update }
