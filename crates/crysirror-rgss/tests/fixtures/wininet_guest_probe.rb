# SPDX-License-Identifier: MPL-2.0
def check(test,label)
  raise "WinINet guest probe: #{label}" unless test
end
def api(name,shape,dll="wininet",r="l")
  Win32API.new(dll,name,shape,r)
end
base=api("VirtualAlloc","llll","kernel32").call(0,8192,0x3000,4)
check(base!=0,"allocated guest memory")
copy=api("memcpy","ppl","ucrtbase","l")
cmp=api("memcmp","ppl","vcruntime140","i")
protect=api("VirtualProtect","lllp","kernel32")
last=api("GetLastError","","kernel32")
put=lambda {|offset,s| copy.call(base+offset,s+"\0",s.bytesize+1)}
agent=put.call(0,"RGSS probe")
server=put.call(64,"127.0.0.1")
url=put.call(128,"PROBE_URL")
header=put.call(1024,"X-Probe: yes\r\nAFTER_LENGTH")
h=api("InternetOpenA","plppl").call(agent,1,nil,nil,0)
c=api("InternetConnectA","lplpplll").call(h,server,80,0,0,3,0,0)
check(h!=0 && c!=0,"guest pointer session and host")
open_url=api("InternetOpenUrlA","lppllp")
r=open_url.call(h,url,header,14,0,0)
close=api("InternetCloseHandle","l")
if PROBE_ALLOWED
  check(r!=0,"authorized HTTP request #{last.call}")
  output=base+4096
  length=base+2000
  nth=base+2008
  query=api("HttpQueryInfoA","llppp")
  check(query.call(r,5,0,length,nth)==0 && last.call==122,"query bytes needed")
  check(cmp.call(length,[2].pack("V"),4)==0,"size output")
  check(query.call(r,5,output,length,nth)==1,"query to guest pointer")
  check(cmp.call(output,"5\0",2)==0 && cmp.call(nth,[1].pack("V"),4)==0,"string and cursor")
  read=api("InternetReadFile","lplp")
  check(protect.call(output,4096,2,base+2016)==1,"protect output")
  check(read.call(r,output,5,length)==0 && last.call==87,"read-only output")
  check(cmp.call(length,[0].pack("V"),4)==0,"failure clears byte count")
  check(read.call(r,base+2100,5,output)==0 && last.call==87,"read-only count")
  check(protect.call(output,4096,4,base+2016)==1,"restore output")
  check(read.call(r,output,3,length)==1 && cmp.call(output,[65,0,255].pack("C*"),3)==0,"retry returns start")
  check(cmp.call(length,[3].pack("V"),4)==0,"byte count")
  check(read.call(r,output,20,length)==1 && cmp.call(output,"BC",2)==0,"partial final read")
  check(cmp.call(length,[2].pack("V"),4)==0,"partial count")
  check(read.call(r,0,0,length)==1 && cmp.call(length,[0].pack("V"),4)==0,"empty read at EOF")
  check(close.call(r)==1,"close request")
else
  check(r==0 && last.call==5,"origin denied")
end
check(close.call(h)==1 && close.call(c)==0 && last.call==6,"invalidated child")
check(api("VirtualFree","lll","kernel32").call(base,0,0x8000)==1,"released guest memory")
File.open("win32-result.txt","wb"){|f|f.write("passed")}
loop { Graphics.update }
