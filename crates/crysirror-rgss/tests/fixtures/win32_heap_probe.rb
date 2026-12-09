# SPDX-License-Identifier: MPL-2.0
def api(name,args,result="l",dll="kernel32")
  Win32API.new(dll,name,args,result)
end
# Win32API integer results are signed; constants below are written as
# unsigned DWORDs, so integers are compared modulo 2**32.
def dword_of(v)
  v.is_a?(Integer) && v>=-0x80000000 && v<=0xffffffff ? v & 0xffffffff : v
end
def check(got,expected,what)
  got=dword_of(got); expected=dword_of(expected)
  raise "#{what}: #{got.inspect} expected #{expected.inspect}" unless got==expected
end
ph=api("GetProcessHeap","").call
check(api("GetProcessHeap","").call,ph,"stable process heap")
create=api("HeapCreate","lll")
destroy=api("HeapDestroy","l")
alloc=api("HeapAlloc","lll")
resize=api("HeapReAlloc","llll")
size=api("HeapSize","lll")
valid=api("HeapValidate","lll")
free=api("HeapFree","lll")
compact=api("HeapCompact","ll")
walk=api("HeapWalk","lp")
last=api("GetLastError","")
set=api("SetLastError","l","v")
crt="ucrtbase"
cmp=api("memcmp","ppl","i","vcruntime140")
copy=api("memcpy","ppl","l",crt)
query=api("VirtualQuery","lpl")
heap=create.call(0,4096,16384)
raise "invalid private heap" unless heap!=0 && heap!=ph
a=alloc.call(heap,8,13)
b=alloc.call(heap,0,56)
check(a%8,0,"aligned")
check(cmp.call(a,"\0"*13,13),0,"fresh zeroed allocation")
check(copy.call(a,"abcdefghijklm",13),a,"store payload")
set.call(12345)
check(resize.call(heap,0x18,a,9000),0,"in place blocked")
check(last.call,12345,"no last-error mutation on allocation failure")
check(size.call(heap,0,a),13,"unchanged size")
check(cmp.call(a,"abcdefghijklm",13),0,"rollback bytes")
moved=resize.call(heap,8,a,9000)
raise "did not relocate" unless moved!=0 && moved!=a
check(cmp.call(moved,"abcdefghijklm",13),0,"relocate preserves")
check(cmp.call(moved+13,"\0"*8987,8987),0,"relocate zeros growth")
check(valid.call(heap,0,a),0,"retired pointer")
check(valid.call(heap,0,moved+1),0,"reject interior")
check(valid.call(ph,0,b),0,"foreign block")
check(valid.call(heap,0,0),1,"heap structure validation")
check(resize.call(heap,0x10,moved,11),moved,"shrink without movement")
check(resize.call(heap,0x18,moved,13),moved,"grow within alignment")
check(cmp.call(moved,"abcdefghijk\0\0",13),0,"zero within aligned tail")
check(alloc.call(heap,0,32000),0,"bounded maximum")
entry="\0"*28+"TAIL"
busy=[]
regions=[]
while walk.call(heap,entry)==1
  address,length=entry.unpack("V2")
  flags=entry.byteslice(10,2).unpack("v")[0]
  busy << [address,length] if (flags&4)!=0
  regions << entry.byteslice(12,16).unpack("V4") if (flags&1)!=0
  raise "heap walk did not advance" if busy.length>2 || regions.length>1
end
check(last.call,259,"end of heap")
check(busy.sort,[[b,56],[moved,13]].sort,"busy entries")
check(regions[0][0]+regions[0][1],16384,"region accounting")
check(entry.byteslice(28,4),"TAIL","PROCESS_HEAP_ENTRY footprint")
check(free.call(heap,0,b),1,"free")
check(free.call(heap,0,moved),1,"free relocated")
raise "no free block" unless compact.call(heap,0)>0
info="?"*28
check(query.call(heap+8192,info,28),28,"compacted pages")
check(info.unpack("V7")[4],0x2000,"returned unused commitment")
check(destroy.call(heap),1,"destroy")
check(query.call(heap,info,28),28,"released heap")
check(info.unpack("V7")[4],0x10000,"released reservation")
check(destroy.call(ph),0,"process heap survives")
malloc=api("malloc","l","l",crt)
calloc=api("calloc","ll","l",crt)
c_free=api("free","l","v",crt)
p=malloc.call(64)
check(valid.call(ph,0,p),1,"malloc backed by process heap")
copy.call(p,"x"*64,64)
c_free.call(p)
check(valid.call(ph,0,p),0,"free releases")
p=calloc.call(8,8)
check(size.call(ph,0,p),64,"calloc count product")
check(cmp.call(p,"\0"*64,64),0,"calloc clears reused bytes")
check(calloc.call(0x80000000,2),0,"calloc overflow")
c_free.call(p)
c_free.call(0)
p=malloc.call(0)
raise "malloc zero failed" if p==0
c_free.call(p)
p=alloc.call(ph,0,0)
check(valid.call(ph,0,p),1,"zero byte live heap block")
check(free.call(ph,0,p),1,"zero byte release")
ga=api("GlobalAlloc","ll")
gf=api("GlobalFree","l")
fl=api("GlobalFlags","l")
gh=api("GlobalHandle","l")
gl=api("GlobalLock","l")
gu=api("GlobalUnlock","l")
gs=api("GlobalSize","l")
gr=api("GlobalReAlloc","lll")
la=api("LocalAlloc","ll")
lf=api("LocalFree","l")
fixed=ga.call(0x40,16)
check(cmp.call(fixed,"\0"*16,16),0,"zero initialized global block")
check(fl.call(fixed),0,"fixed flags")
check(gl.call(fixed),fixed,"fixed lock")
check(gh.call(fixed),fixed,"fixed identity")
check(gu.call(fixed),1,"fixed unlock")
copy.call(fixed,"abcdefghijklmnop",16)
h=gr.call(fixed,999,0x182)
raise "conversion did not create movable handle" if h==0 || h==fixed
check(gs.call(h),16,"modify preserves size")
check(gh.call(fixed),h,"pointer to new movable handle")
check(gl.call(h),fixed,"lock original data")
check(gl.call(h),fixed,"second lock")
check(fl.call(h),0x102,"discardable and two locks")
set.call(12345)
check(gr.call(h,0,2),0,"reject discard while locked")
check(last.call,12345,"locked discard preserves last error")
check(gu.call(h),1,"one lock remains")
check(gu.call(h),0,"last lock released")
check(last.call,0,"successful last unlock")
check(gu.call(h),0,"no lock remains")
check(last.call,158,"not locked")
check(gr.call(h,100000,0x42),h,"stable movable handle")
ptr=gl.call(h)
raise "expected relocation" if ptr==fixed || ptr==0
check(cmp.call(ptr,"abcdefghijklmnop",16),0,"moved data")
check(cmp.call(ptr+99990,"\0"*10,10),0,"zeroed extension")
check(cmp.call(h,[ptr].pack("V"),4),0,"handle contains current data pointer")
check(gh.call(ptr),h,"current pointer ownership")
check(gu.call(h),0,"unlock moved data")
check(gr.call(h,0,2),h,"discard unlocked block")
check(fl.call(h),0x4100,"discarded flag")
check(gs.call(h),0,"discarded size")
check(gl.call(h),0,"discarded lock")
check(last.call,157,"discarded error")
check(gr.call(h,31,0x42),h,"restore discarded block")
check(cmp.call(gl.call(h),"\0"*31,31),0,"restored allocation")
check(lf.call(h),0,"local free accepts locked global handle")
check(fl.call(h),0x8000,"invalid flags sentinel")
check(last.call,6,"invalid handle")
check(gf.call(h),h,"failed global free returns handle")
check(last.call,6,"failed global free status")
h=ga.call(0x2102,0)
check(fl.call(h),0x6100,"discarded DDE handle")
check(gr.call(h,25,0x42),h,"restore DDE data")
ptr=gl.call(h)
entry="\0"*28
seen=false
128.times do
  break if walk.call(ph,entry)==0
  if entry.unpack("V")[0]==ptr
    check(entry.byteslice(10,2).unpack("v")[0],0x34,"walk movable shared flags")
    check(entry.byteslice(12,4).unpack("V")[0],h,"walk owner")
    seen=true
    break
  end
end
check(seen,true,"movable data in heap walk")
check(gf.call(h),0,"release global handle")
local=la.call(0x42,17)
check(gs.call(local),17,"local size via global API")
check(cmp.call(gl.call(local),"\0"*17,17),0,"local zero fill")
check(lf.call(local),0,"local free")
check(gf.call(la.call(0,7)),0,"global free of fixed local data")
check(gh.call(0),0,"null handle lookup")
check(last.call,87,"null handle lookup error")
File.open("win32-result.txt","wb"){|f|f.write("passed")}
loop { Graphics.update }
