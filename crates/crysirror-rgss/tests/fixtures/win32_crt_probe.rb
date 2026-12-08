# SPDX-License-Identifier: MPL-2.0
def api(dll, name, args, result="l")
  Win32API.new(dll,name,args,result)
end
# Win32API integer results are signed; constants below are written as
# unsigned DWORDs, so integers are compared modulo 2**32.
def dword_of(v)
  v.is_a?(Integer) && v>=-0x80000000 && v<=0xffffffff ? v & 0xffffffff : v
end
def eq(got,want,label)
  got=dword_of(got); want=dword_of(want)
  got=got.unpack("C*") if got.is_a?(String)
  want=want.unpack("C*") if want.is_a?(String)
  raise "#{label}: #{got.inspect} expected #{want.inspect}" unless got==want
end
def at(s,i,n)
  s.respond_to?(:byteslice) ? s.byteslice(i,n) : s[i,n]
end
u="ucrtbase"
cmp=api("vcruntime140","memcmp","ppl","i")
argc=api(u,"__p___argc","").call
argv=api(u,"__p___argv","").call
n="\0"*4; api("vcruntime140","memcpy","ppl","v").call(n,argc,4)
eq(n.unpack("V")[0],1,"argc")
pp_="\0"*4; api("vcruntime140","memcpy","ppl","v").call(pp_,argv,4)
first="\0"*4; api("vcruntime140","memcpy","ppl","v").call(first,pp_.unpack("V")[0],4)
eq(cmp.call(first.unpack("V")[0],"C:\\Game.exe\0",12),0,"argv[0]")
c="\0"*4; v="\0"*4; e="\0"*4
eq(api(u,"__getmainargs","ppplp").call(c,v,e,0,0),0,"__getmainargs")
eq(c.unpack("V")[0],1,"main argc")
eq(e.unpack("V")[0]!=0,true,"environment table")
api(u,"srand","l","v").call(1)
eq([api(u,"rand","").call,api(u,"rand","").call],[41,18467],"MSVC rand sequence")
eq(api(u,"_controlfp","ll").call(0,0),0x9001f,"default control word")
eq(api(u,"_controlfp","ll").call(0x300,0x300),0x9031f,"precision control")
t="\0"*8
eq(api(u,"_time64","p").call(t)>1_700_000_000,true,"_time64")
eq(api(u,"_setmode","ll").call(1,0x8000),0x4000,"_setmode previous")
eq(api(u,"signal","ll").call(2,0x401000),0,"SIG_DFL previous")
eq(api(u,"signal","ll").call(2,0),0x401000,"previous handler")
eq(api(u,"signal","ll").call(99,0),0xffffffff,"SIG_ERR")
buf="\0"*64
d=[1.5].pack("E").unpack("V2")
n=api(u,"sprintf","pppll").call(buf,"%s|%5.2f","ab",d[0],d[1])
eq(at(buf,0,n+1),"ab| 1.50\0","sprintf double")
n=api(u,"sprintf","ppll").call(buf,"%-4d|%08X",-7,0xBEEF)
eq(at(buf,0,n+1),"-7  |0000BEEF\0","sprintf integers")
eq(api(u,"printf","p","i").call("x"),-1,"no stdout")
mem=Win32API.new("ucrtbase","??2@YAPAXI@Z","l","l").call(32)
eq(mem!=0,true,"operator new")
Win32API.new("ucrtbase","??3@YAXPAX@Z","l","v").call(mem)
eq(api(u,"_initterm","ll").call(0,0),0,"empty initializer table")
eq(api(u,"_configthreadlocale","l").call(0),2,"global locale")
eq(api(u,"atexit","l").call(0x401000),0,"atexit registers")
# BASS without a tracker decoder.
eq(api("bass","BASS_Init","lllll").call(-1,44100,0,1,0),1,"BASS_Init")
eq(api("bass","BASS_Init","lllll").call(-1,44100,0,1,0),0,"already initialized")
eq(api("bass","BASS_ErrorGetCode","").call,14,"BASS_ERROR_ALREADY")
eq(api("bass","BASS_MusicLoad","llllll").call(0,0,0,0,0,0),0,"tracker load")
eq(api("bass","BASS_ErrorGetCode","").call,41,"BASS_ERROR_FILEFORM")
eq(api("bass","BASS_Free","").call,1,"BASS_Free")
# DirectX creation exports.
out="\0"*4
eq(api("ddraw","DirectDrawCreate","lpl").call(0,out,0),0,"DirectDrawCreate")
obj=out.unpack("V")[0]
vt="\0"*8; api("vcruntime140","memcpy","ppl","v").call(vt,obj,8)
eq(vt.unpack("V2")[1],1,"reference count")
eq(vt.unpack("V")[0]!=0,true,"vtable")
eq(api("ddraw","DirectDrawCreate","lpl").call(0,out,1),0x80040110,"no aggregation")
eq(api("dsound","DirectSoundCreate","lpl").call(0,out,0),0,"DirectSoundCreate")
eq(api("dinput","DirectInputCreateA","llpl").call(0x400000,0x700,out,0),0,"DirectInputCreateA")
eq(api("kernel32","Beep","ll").call(10,10),0,"Beep frequency range")
eq(api("kernel32","Beep","ll").call(440,30),1,"Beep")
File.open("win32-result.txt","wb"){|f| f.write("passed")}
loop { Graphics.update }
