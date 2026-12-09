# SPDX-License-Identifier: MPL-2.0
def api(dll,name,args,result="l")
  Win32API.new(dll,name,args,result)
end
def ticks(bytes)
  lo,hi=bytes.unpack("V2")
  (hi<<32)+lo
end
def demand(ok, label)
  raise "Win32 system probe: #{label}" unless ok
end
u="user32"
k="kernel32"
set=api(u,"SetRect","pllll")
inside=api(u,"PtInRect","pll")
empty=api(u,"IsRectEmpty","p")
inter=api(u,"IntersectRect","ppp")
a="?"*16+"tail"
b="?"*16
demand(set.call(a,-2,-3,4,7)==1 && a.byteslice(16,4)=="tail","set and trailing bytes")
demand(inside.call(a,-2,-3)==1 && inside.call(a,4,0)==0 && inside.call(a,1,7)==0,"exclusive edges")
demand(api(u,"CopyRect","pp").call(b,a)==1 && b.unpack("l4")==[-2,-3,4,7],"copy")
demand(api(u,"InflateRect","pll").call(a,-1,2)==1 && a.unpack("l4")==[-1,-5,3,9],"inflate")
demand(inter.call(b,a,b)==1 && b.unpack("l4")==[-1,-3,3,7],"intersection alias")
set.call(a,3,-3,8,4)
demand(inter.call(b,b,a)==0 && b.unpack("l4")==[0,0,0,0],"touching edges")
demand(empty.call(b)==1 && empty.call(a)==0 && empty.call(0)==1,"empty")
demand(api(u,"SetRectEmpty","p").call(a)==1 && a.unpack("l4")==[0,0,0,0],"clear")
last=api(k,"GetLastError","")
api(k,"SetLastError","l","v").call(123456)
get=api(k,"FileTimeToSystemTime","pp")
put=api(k,"SystemTimeToFileTime","pp")
st="?"*16
ft="?"*8
demand(get.call([0,0].pack("V2"),st)==1 && st.unpack("v8")==[1601,1,1,1,0,0,0,0],"NT epoch")
demand(put.call([1970,1,65535,1,0,0,0,0].pack("v8"),ft)==1 && ft.unpack("V2")==[3577643008,27111902],"Unix epoch")
demand(last.call==123456,"success preserves last error")
demand(get.call(ft,st)==1 && st.unpack("v8")==[1970,1,4,1,0,0,0,0],"Unix weekday")
untouched=ft.dup
demand(put.call([1900,2,4,29,0,0,0,0].pack("v8"),ft)==0 && ft==untouched && last.call==87,"invalid non-leap day")
demand(put.call([2000,2,0,29,22,59,17,888].pack("v8"),ft)==1 && get.call(ft,st)==1 && st.unpack("v8")==[2000,2,2,29,22,59,17,888],"leap day")
demand(get.call([0,2147483648].pack("V2"),st)==0 && last.call==87,"signed time limit")
api(k,"GetSystemTime","p","v").call(st)
api(k,"GetSystemTimeAsFileTime","p","v").call(ft)
demand(ticks(ft)>=HOST_START_TICKS-20000000 && ticks(ft)<HOST_START_TICKS+900000000,"UTC clock compared to host timestamp")
today=st.unpack("v8")
demand(get.call(ft,st)==1 && (today[0]-st.unpack("v8")[0]).abs<=1 && today[0]>=2020,"wall clocks")
freq="?"*8
qpc=api(k,"QueryPerformanceCounter","p")
demand(api(k,"QueryPerformanceFrequency","p").call(freq)==1 && freq.unpack("V2")==[10000000,0],"QPC units")
before="?"*8
after="?"*8
demand(qpc.call(before)==1,"first counter")
t1=api(k,"GetTickCount","").call
t2=api("winmm","timeGetTime","").call
demand(qpc.call(after)==1 && (before.unpack("V2").reverse <=> after.unpack("V2").reverse)<=0,"monotonic counter")
demand(((t2-t1)&0xffffffff)<10000,"shared uptime")
alloc=api(k,"TlsAlloc","")
get_tls=api(k,"TlsGetValue","l")
set_tls=api(k,"TlsSetValue","ll")
free=api(k,"TlsFree","l")
slot=alloc.call
other=alloc.call
demand(slot!=other && slot!=-1,"TLS indices")
api(k,"SetLastError","l","v").call(999)
demand(get_tls.call(slot)==0 && last.call==0,"initial slot clears last error")
demand(set_tls.call(slot,0xfedcba98)==1 && (get_tls.call(slot) & 0xffffffff)==0xfedcba98 && get_tls.call(other)==0,"slot isolation")
demand(free.call(slot)==1 && free.call(slot)==0 && last.call==87,"free twice")
demand(get_tls.call(4294967295)==0 && last.call==87,"invalid index")
demand(get_tls.call(alloc.call)==0,"reused value cleared")
mul=api(k,"MulDiv","iii","i")
demand(mul.call(-3,1,2)==-2 && mul.call(7,3,2)==11 && mul.call(2147483647,2,2)==2147483647 && mul.call(5,5,0)==-1,"MulDiv")
cnt=[2147483647].pack("V")+"x"
demand(api(k,"InterlockedIncrement","p").call(cnt)==-2147483648 && cnt.unpack("V")[0]==2147483648,"increment wraps")
demand(api(k,"InterlockedDecrement","p").call(cnt)==2147483647 && cnt.byteslice(4,1)=="x","decrement")
localize=api(k,"FileTimeToLocalFileTime","pp")
unlocalize=api(k,"LocalFileTimeToFileTime","pp")
localtime="?"*8
roundtrip="!"*8
demand(localize.call(ft,localtime)==1 && unlocalize.call(localtime,roundtrip)==1 && ft==roundtrip,"current-zone round trip")
demand(ticks(localtime)-ticks(ft)==HOST_UTC_OFFSET*10000000,"local bias compared to host")
api(k,"GetLocalTime","p","v").call(st)
local_words=st.unpack("v8")
demand(put.call(st,roundtrip)==1 && (ticks(roundtrip)-ticks(localtime)).abs < 300000000,"local calendar compared to localized wall clock")
demand(put.call([1999,12,0,31,23,59,59,0].pack("v8"),ft)==1,"FAT input")
date="??x"
clock="??y"
dos=api(k,"FileTimeToDosDateTime","ppp")
demand(dos.call(ft,date,clock)==1 && date.unpack("v")[0]==10273 && clock.unpack("v")[0]==0,"FAT midnight rollover")
demand(date.byteslice(2,1)=="x" && clock.byteslice(2,1)=="y","WORD outputs")
demand(dos.call([0,0].pack("V2"),date,clock)==0 && last.call==87,"FAT range")
demand(api(k,"lstrlenA","p").call("abc\0xyz")==3 && api(k,"lstrlenA","p").call(nil)==0,"ANSI length")
demand(api(k,"lstrlenW","p").call([0x3042,0xd83d,0xde00,0,80].pack("v*"))==3,"UTF16 length in code units")
File.open("win32-result.txt","wb"){|f|f.write("passed")}
loop { Graphics.update }
