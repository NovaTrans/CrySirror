# SPDX-License-Identifier: MPL-2.0
def check(ok, label)
  raise "NLS: #{label}" unless ok
end
def api(name, args, result="l")
  Win32API.new("kernel32", name, args, result)
end
acp=api("GetACP","").call
oem=api("GetOEMCP","").call
info=api("GetCPInfo","lp")
valid=api("IsValidCodePage","l")
lead=api("IsDBCSLeadByte","l")
lead_ex=api("IsDBCSLeadByteEx","ll")
last=api("GetLastError","")
api("SetLastError","l","v").call(1234)
check(acp==932 && oem==932, "Japanese ANSI/OEM profile")
records=NLS_EXPECTATIONS
records.each do |row|
  number,width,default,ranges=row
  output="?"*18+"TAIL"
  check(info.call(number,output)==1,"GetCPInfo #{number}")
  check(output.unpack("V")[0]==width && output.byteslice(4,2).unpack("C*")==[default,0],"width/default #{number}")
  check(output.byteslice(6,12).unpack("C*")==ranges && output.byteslice(18,4)=="TAIL","lead ranges and write extent #{number}")
  check(valid.call(number)==(number<4 ? 0 : 1),"validity #{number}")
  probes=[0,0x7f,0x80,0xff]
  ranges.each{|n| probes.concat([n-1,n,n+1]) if n>0}
  probes.uniq.each do |b|
    expected=false
    (0...6).each{|i| lo=ranges[i*2]; hi=ranges[i*2+1]; expected=true if lo!=0 && b>=lo && b<=hi}
    check(lead_ex.call(number,b)==(expected ? 1 : 0),"lead #{number}/#{b}")
    if number==932
      check(lead.call(b)==(expected ? 1 : 0),"default lead #{b}")
    end
  end
end
check(last.call==1234,"successful operations preserve last error")
out="!"*20
check(info.call(0x12345678,out)==0 && last.call==87 && out=="!"*20,"invalid page")
check(valid.call(0x12345678)==0 && lead_ex.call(0x12345678,0x81)==0,"unknown page")
check(info.call(932,nil)==0 && last.call==87,"null output")
File.open("win32-result.txt","wb"){|f| f.write("passed")}
loop {Graphics.update}
