# SPDX-License-Identifier: MPL-2.0
# Guest x86 code reached from scripts, as RGSS scripts use it.
# GUEST_SNIPPETS
def api(name, args, result="l", dll="user32")
  Win32API.new(dll,name,args,result)
end
def k32(name, args, result="l")
  Win32API.new("kernel32",name,args,result)
end
def eq(got,want,label)
  got=got & 0xffffffff if got.is_a?(Integer) && want.is_a?(Integer)
  want=want & 0xffffffff if want.is_a?(Integer)
  raise "#{label}: #{got.inspect} expected #{want.inspect}" unless got==want
end
def patch(code, marker, value)
  i=code.index([marker].pack("V"))
  raise "marker #{marker.to_s(16)}" unless i
  code[0,i]+[value].pack("V")+code[i+4..-1]
end
# 1. Machine code in a Ruby string.
add=GUEST_CODE[GUEST_ADD,GUEST_POKE-GUEST_ADD]
eq(Win32API.new("user32","CallWindowProcA","plllll".sub("ll","l"),"l").call(add,0,30,12,0),42,"machine code in a Ruby string")
# 2. Code in guest memory, with a Ruby buffer argument shared with the code.
base=k32("VirtualAlloc","llll").call(0,4096,0x3000,0x40)
counter_cell=k32("VirtualAlloc","llll").call(0,4096,0x3000,4)
u32=k32("GetModuleHandleA","p").call("user32")
k32h=k32("GetModuleHandleA","p").call("kernel32")
defproc=k32("GetProcAddress","lp").call(u32,"DefWindowProcA")
code=GUEST_CODE.dup
code=patch(code,0x11111111,counter_cell)
code=patch(code,0x22222222,defproc)
code=patch(code,0x33333333,base+GUEST_HANDLER)
Win32API.new("vcruntime140","memcpy","ppl","l").call(base,code,code.size)
buf="\0"*4
eq(Win32API.new("user32","CallWindowProcA","lplll","l").call(base+GUEST_POKE,buf,0,0,0),1,"poke")
eq(buf.unpack("V")[0],0x12345678,"guest wrote into the Ruby buffer")
# 3. Guest code calling an import.
tick=k32("GetProcAddress","lp").call(k32h,"GetTickCount")
t=Win32API.new("user32","CallWindowProcA","lllll","l").call(base+GUEST_CALLIMPORT,0,0,tick,0)
eq((t-k32("GetTickCount","").call).abs<1000,true,"GetTickCount through the import thunk")
# 4. A guest callback from an enumeration.
eq(k32("EnumSystemLocalesA","ll").call(base+GUEST_COUNTER,1),1,"EnumSystemLocalesA")
c="\0"*4; Win32API.new("vcruntime140","memcpy","ppl","v").call(c,counter_cell,4)
eq(c.unpack("V")[0],3,"callback ran once per installed locale")
# 5. A window class with a guest window procedure.
name="GuestClass\0"
cls_name=k32("VirtualAlloc","llll").call(0,4096,0x3000,4)
Win32API.new("vcruntime140","memcpy","ppl","l").call(cls_name,name,name.size)
wc=[0,base+GUEST_WNDPROC,0,0,0x400000,0,0,6,0,cls_name].pack("V10")
eq(api("RegisterClassA","p").call(wc)>=0xc000,true,"guest class")
hwnd=api("CreateWindowExA","lplllllllllp").call(0,"GuestClass","guest",0,0,0,100,100,0,0,0x400000,0)
eq(hwnd!=0,true,"window with guest procedure (WM_NCCREATE through DefWindowProc)")
eq(api("SendMessageA","llll").call(hwnd,0x401,0,0),42,"guest procedure handled WM_USER+1")
eq(api("SendMessageA","lllp").call(hwnd,0x0c,0,"text"),1,"DefWindowProc fallback")
tb="\0"*16
eq(api("GetWindowTextA","lpl").call(hwnd,tb,16),4,"text set through the fallback")
eq(api("DestroyWindow","l").call(hwnd),1,"destroy with guest messages")
# 6. Structured exception handling inside guest code.
eq(Win32API.new("user32","CallWindowProcA","lllll","l").call(base+GUEST_SEH,0,0,0,0),55,"access fault handled by an FS:[0] frame")
# 7. A guest thread.
cell=k32("VirtualAlloc","llll").call(0,4096,0x3000,4)
tid="\0"*4
th=k32("CreateThread","llllll").call(0,0,base+GUEST_THREAD,cell,0,0)
eq(th!=0,true,"CreateThread")
eq(k32("WaitForSingleObject","ll").call(th,2000),0,"thread finished")
code_out="\0"*4
eq(k32("GetExitCodeThread","lp").call(th,code_out),1,"exit code")
eq(code_out.unpack("V")[0],7,"thread return value")
v="\0"*4; Win32API.new("vcruntime140","memcpy","ppl","v").call(v,cell,4)
eq(v.unpack("V")[0],cell*2 & 0xffffffff,"thread wrote its result")
# 8. x87 result of an import called from guest code.
sq=k32("GetProcAddress","lp").call(k32("GetModuleHandleA","p").call("ucrtbase"),"sqrt")
eq(Win32API.new("user32","CallWindowProcA","lllll","l").call(base+GUEST_FSQRT,0,0,sq,0),5000,"sqrt(25) in ST0")
File.open("win32-result.txt","wb"){|f| f.write("passed")}
loop { Graphics.update }
