# SPDX-License-Identifier: MPL-2.0
# Game DLLs (native/testdll.dll and dep.dll in the game folder) mapped into
# guest memory and called through Win32API, LoadLibrary and GetProcAddress.
def eq(got,want,label)
  got=got & 0xffffffff if got.is_a?(Integer) && want.is_a?(Integer)
  want=want & 0xffffffff if want.is_a?(Integer)
  raise "#{label}: #{got.inspect} expected #{want.inspect}" unless got==want
end
def dll(name,args="",result="l")
  Win32API.new("testdll",name,args,result)
end
def k32(name,args,result="l")
  Win32API.new("kernel32",name,args,result)
end
def raises(label,pattern)
  yield
rescue Exception => e
  raise "#{label}: #{e.message}" unless e.message =~ pattern
else
  raise "#{label}: no error"
end
eq(dll("add","ll").call(30,12),42,"export call")
eq(dll("counts").call & 0xff,0x11,"DllMain and TLS callback attach once")
buf="\0"*5
eq(dll("fill","pl").call(buf,5),5,"Ruby buffer argument")
eq(buf,"abcde","buffer written by the DLL")
eq(dll("mul","ll").call(6,7),42,"import from a game DLL")
eq(dll("length","p").call("hello"),5,"import from KERNEL32")
eq(dll("fwd_len","p").call("abc"),3,"export forwarded to KERNEL32")
eq(dll("tls_next").call,41,"implicit TLS initial value")
eq(dll("tls_next").call,42,"implicit TLS persists")
eq(dll("seh","l").call(0),1,"__try without a fault")
eq(dll("seh","l").call(1),2,"__except after an access violation")
eq(dll("cxx","l").call(0),0,"C++ try without a throw")
eq(dll("cxx","l").call(5),16,"C++ throw and catch by type")
eq(dll("thread_tls").call,40,"a new thread has its own TLS block")
c=dll("counts").call
eq([c>>8 & 0xf, c>>12 & 0xf],[1,1],"DLL_THREAD_ATTACH and DETACH")
raises("unresolved import",/kernel32\.dll!CrySirrorMissingExport/) { dll("missing").call }
eq(dll("add","ll").call(1,2),3,"calls continue after a failed call")
h=k32("GetModuleHandleA","p").call("testdll.dll")
eq(h!=0,true,"module handle")
eq(k32("LoadLibraryA","p").call("TESTDLL"),h,"LoadLibrary finds the loaded module")
eq(k32("FreeLibrary","l").call(h),1,"FreeLibrary")
add=k32("GetProcAddress","lp").call(h,"add")
eq(Win32API.new("user32","CallWindowProcA","lllll","l").call(add,20,22,0,0),42,"GetProcAddress address is callable")
name="\0"*64
n=k32("GetModuleFileNameA","lpl").call(h,name,64)
eq(name[0,n],"C:\\testdll.dll","module file name")
eq(k32("LoadLibraryA","p").call("nosuch.dll"),0,"missing DLL")
eq(k32("GetLastError","").call,126,"ERROR_MOD_NOT_FOUND")
raises("Win32API missing DLL",/LoadLibrary: nosuch/) { Win32API.new("nosuch","f","","l") }
raises("Win32API missing export",/GetProcAddress: nope or nopeA/) { Win32API.new("testdll","nope","","l") }
eq(Win32API.new("msvcrt","strlen","p","l").call("abcd"),4,"msvcrt binds to the built-in CRT")
eq(k32("LoadLibraryA","p").call("msvcr71.dll")!=0,true,"Visual C++ runtime names load")
# Resources of game DLLs and LoadLibraryEx mappings.
u32=lambda{|n,a| Win32API.new("user32",n,a,"l")}
text="\0"*32
eq(u32.call("LoadStringA","llpl").call(h,7,text,32),13,"string resource of a game DLL")
eq(text.unpack("Z*")[0],"native string","game DLL string text")
eq(k32("LoadLibraryExA","pll").call("testdll.dll",0,2),h,"data-file request returns the loaded image")
k32("FreeLibrary","l").call(h)
data=k32("LoadLibraryExA","pll").call("res.dll",0,2)
eq(data & 3,1,"LOAD_LIBRARY_AS_DATAFILE handle")
eq(k32("GetModuleHandleA","p").call("res.dll"),0,"data files are not modules")
eq(u32.call("LoadStringA","llpl").call(data,9,text,32),13,"string from a data file")
eq(text.unpack("Z*")[0],"resource only","data file string text")
eq(k32("FindResourceA","lll").call(data,1,6)!=0,true,"FindResource in a data file")
eq(k32("GetProcAddress","lp").call(data,"res_value"),0,"no exports in a data file")
eq(k32("FreeLibrary","l").call(data),1,"free data file")
image=k32("LoadLibraryExA","pll").call("res.dll",0,0x20)
eq(image & 3,2,"LOAD_LIBRARY_AS_IMAGE_RESOURCE handle")
eq(u32.call("LoadStringA","llpl").call(image,9,text,32),13,"string from an image-resource mapping")
eq(k32("FreeLibrary","l").call(image),1,"free image-resource mapping")
plain=k32("LoadLibraryExA","pll").call("res.dll",0,1)
eq(plain!=0 && plain & 3==0,true,"DONT_RESOLVE_DLL_REFERENCES maps the image")
rv=k32("GetProcAddress","lp").call(plain,"res_value")
eq(Win32API.new("user32","CallWindowProcA","lllll","l").call(rv,0,0,0,0),9,"export of a DONT_RESOLVE mapping")
eq(k32("FreeLibrary","l").call(plain),1,"free DONT_RESOLVE mapping")
File.open("win32-result.txt","wb"){|f| f.write("passed")}
loop { Graphics.update }
