# SPDX-License-Identifier: MPL-2.0
def api(name, args, result="l", dll="kernel32")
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
def w(s)
  s.unpack("U*").pack("v*")
end
last=api("GetLastError","")
cmp=api("memcmp","ppl","i","vcruntime140")
# Identity
eq(api("GetCurrentProcess","").call,0xffffffff,"process pseudo handle")
eq(api("GetCurrentThread","").call,0xfffffffe,"thread pseudo handle")
eq(api("GetCurrentProcessId","").call,0x1000,"pid")
eq(api("GetCurrentThreadId","").call,0x1004,"tid")
eq(api("GetVersion","").call,0x23f00206,"GetVersion 6.2.9200")
vi=[156].pack("V")+"\0"*152
eq(api("GetVersionExA","p").call(vi),1,"GetVersionExA")
eq(at(vi,4,16).unpack("V4"),[6,2,9200,2],"version fields")
bad=[12].pack("V")+"\0"*8
eq(api("GetVersionExA","p").call(bad),0,"bad version size")
eq(last.call,122,"version size error")
eq(api("GetCommandLineA","","p").call,"\"C:\\Game.exe\"","command line string")
ptr=api("GetCommandLineA","").call
eq(cmp.call(ptr,"\"C:\\Game.exe\"\0",15),0,"command line guest pointer")
eq(api("GetCommandLineA","").call,ptr,"stable pointer")
si="\0"*68
api("GetStartupInfoA","p").call(si)
eq(at(si,0,4).unpack("V")[0],68,"startup cb")
eq(cmp.call(at(si,8,4).unpack("V")[0],"WinSta0\\Default\0",16),0,"desktop")
# Modules
gmh=api("GetModuleHandleA","p")
eq(gmh.call(nil),0x400000,"image base")
eq(gmh.call("game.exe"),0x400000,"exe by name")
k32=gmh.call("KERNEL32")
eq(k32!=0,true,"kernel32 mapped")
eq(gmh.call("nosuch.dll"),0,"missing module")
eq(last.call,126,"module not found")
name="\0"*64
eq(api("GetModuleFileNameA","lpl").call(0,name,64),11,"exe file name")
eq(at(name,0,12),"C:\\Game.exe\0","exe path")
eq(api("GetModuleFileNameA","lpl").call(0,name,5),5,"truncated name")
eq(last.call,122,"truncation error")
eq(at(name,0,5),"C:\\G\0","truncated bytes")
wname="\0"*128
eq(api("GetModuleFileNameW","lpl").call(k32,wname,64),32,"kernel32 path W")
eq(at(wname,0,64),w("C:\\Windows\\System32\\kernel32.dll"),"kernel32 path")
user=api("LoadLibraryA","p").call("user32.dll")
eq(user!=0,true,"LoadLibrary builtin")
eq(api("LoadLibraryA","p").call("native.dll"),0,"no native DLLs")
eq(last.call,126,"native load error")
proc_=api("GetProcAddress","lp").call(k32,"GetTickCount")
eq(proc_>k32,true,"export address")
eq(api("GetProcAddress","lp").call(k32,"NoSuchExport"),0,"missing export")
eq(last.call,127,"proc not found")
eq(api("FreeLibrary","l").call(user),1,"FreeLibrary")
h="\0"*4
eq(api("GetModuleHandleExW","lpp").call(2,w("kernel32.dll")+"\0\0",h),1,"GetModuleHandleExW")
eq(h.unpack("V")[0],k32,"same handle")
enc=api("EncodePointer","l").call(0x12345678)
eq(api("DecodePointer","l").call(enc),0x12345678,"pointer round trip")
eq(api("IsDebuggerPresent","").call,0,"no debugger")
eq(api("IsProcessorFeaturePresent","l").call(10),1,"SSE2")
eq(api("IsProcessorFeaturePresent","l").call(7),0,"no 3DNow")
# the guest CPU's features: MMX yes; SSE3 and XSAVE no
eq(api("IsProcessorFeaturePresent","l").call(3),1,"MMX")
eq(api("IsProcessorFeaturePresent","l").call(13),0,"no SSE3")
eq(api("IsProcessorFeaturePresent","l").call(17),0,"no XSAVE")
eq(api("SetErrorMode","l").call(1),0,"error mode previous")
eq(api("SetErrorMode","l").call(0),1,"error mode stored")
eq(api("SetHandleCount","l").call(40),40,"SetHandleCount")
eq(api("SetUnhandledExceptionFilter","l").call(0x401000),0,"filter")
eq(api("SetUnhandledExceptionFilter","l").call(0),0x401000,"filter previous")
eq(api("AddVectoredExceptionHandler","ll").call(1,0x401000)!=0,true,"vectored handler")
code="\0"*4
eq(api("GetExitCodeProcess","lp").call(0xffffffff,code),1,"exit code")
eq(code.unpack("V")[0],259,"STILL_ACTIVE")
eq(api("SetThreadPriority","ll").call(0xfffffffe,2),1,"priority")
eq(api("GetThreadPriority","l").call(0xfffffffe),2,"priority readback")
eq(api("GetThreadPriority","l").call(1234),0x7fffffff,"bad thread")
eq(api("SetPriorityClass","ll").call(0xffffffff,0x80),1,"priority class")
eq(api("SetThreadDescription","lp").call(0xfffffffe,w("main")+"\0\0"),0,"thread description S_OK")
g=[0].pack("V")
eq(api("SetThreadStackGuarantee","p").call(g),1,"stack guarantee")
tid="\0"*4
gt=api("CreateThread","llllll").call(0,0,0x401000,0,4,tid)
eq(gt!=0 && tid.unpack("V")[0]!=0,true,"suspended guest thread")
eq(api("TerminateThread","ll").call(gt,7),1,"terminate guest thread")
ec="\0"*4
eq(api("GetExitCodeThread","lp").call(gt,ec),1,"terminated exit code")
eq(ec.unpack("V")[0],7,"terminated exit value")
eq(api("WaitForSingleObject","ll").call(gt,0),0,"terminated thread signaled")
eq(api("CloseHandle","l").call(gt),1,"close guest thread")
dup="\0"*4
eq(api("DuplicateHandle","lllplll").call(0xffffffff,0xfffffffe,0xffffffff,dup,0,0,2),1,"duplicate thread")
th=dup.unpack("V")[0]
eq(api("GetThreadPriority","l").call(th),2,"real thread handle")
eq(api("WaitForSingleObject","ll").call(th,10),258,"running thread wait times out")
eq(api("CloseHandle","l").call(th),1,"close thread handle")
t0=api("GetTickCount","").call
api("Sleep","l").call(50)
eq(api("GetTickCount","").call-t0>=50,true,"Sleep blocks")
tz="\0"*172
eq(api("GetTimeZoneInformation","p").call(tz),0,"time zone unknown rules")
st="\0"*16
eq(api("SetLocalTime","p").call(st),0,"no clock privilege")
eq(last.call,1314,"privilege")
a1=api("GlobalAddAtomA","p").call("CrySirror")
eq(a1>=0xc000,true,"string atom")
eq(api("GlobalAddAtomA","p").call("CRYSIRROR"),a1,"case-insensitive atom")
eq(api("GlobalAddAtomA","p").call("#42"),42,"integer atom")
heap=api("GetProcessHeap","").call
eq(api("HeapSetInformation","llpl").call(heap,0,[2].pack("V"),4),1,"LFH")
teb=api("NtCurrentTeb","",'l',"ntdll").call
eq(cmp.call(teb+0x18,[teb].pack("V"),4),0,"TEB self pointer")
eq(cmp.call(teb+0x24,[0x1004].pack("V"),4),0,"TEB thread id")
# Console: a GUI process has none.
eq(api("GetStdHandle","l").call(-11),0,"no stdout")
eq(api("GetStdHandle","l").call(5),0xffffffff,"bad std handle")
eq(api("SetStdHandle","ll").call(-11,0x1234),1,"SetStdHandle")
eq(api("GetStdHandle","l").call(-11),0x1234,"stored std handle")
mode="\0"*4
eq(api("GetConsoleMode","lp").call(0x1234,mode),0,"no console mode")
eq(last.call,6,"console handle")
eq(api("WriteConsoleA","lplpl").call(0x1234,"x",1,mode,0),0,"no console write")
eq(api("SetConsoleCtrlHandler","ll").call(0x401000,1),1,"ctrl handler add")
eq(api("SetConsoleCtrlHandler","ll").call(0x401000,0),1,"ctrl handler remove")
# Synchronization records
cs="\0"*24
api("InitializeCriticalSection","p").call(cs)
eq(at(cs,4,4).unpack("V")[0],0xffffffff,"free lock count")
api("EnterCriticalSection","p").call(cs)
api("EnterCriticalSection","p").call(cs)
eq(at(cs,8,8).unpack("V2"),[2,0x1004],"recursion and owner")
api("LeaveCriticalSection","p").call(cs)
api("LeaveCriticalSection","p").call(cs)
eq(at(cs,8,8).unpack("V2"),[0,0],"released")
api("DeleteCriticalSection","p").call(cs)
eq(api("InitializeCriticalSectionAndSpinCount","pl").call(cs,4000),1,"spin count")
eq(at(cs,20,4).unpack("V")[0],4000,"spin stored")
srw=[0].pack("V")
api("AcquireSRWLockShared","p").call(srw)
api("AcquireSRWLockShared","p").call(srw)
eq(api("TryAcquireSRWLockExclusive","p").call(srw)&0xff,0,"exclusive blocked by readers")
api("ReleaseSRWLockShared","p").call(srw)
api("ReleaseSRWLockShared","p").call(srw)
eq(srw.unpack("V")[0],0,"readers released")
eq(api("TryAcquireSRWLockExclusive","p").call(srw)&0xff,1,"exclusive acquired")
api("ReleaseSRWLockExclusive","p").call(srw)
once=[0].pack("V"); pend=[9].pack("V"); ctx=[0].pack("V")
eq(api("InitOnceBeginInitialize","plpp").call(once,0,pend,ctx),1,"begin once")
eq(pend.unpack("V")[0],1,"pending")
eq(api("InitOnceComplete","plp").call(once,0,0x1230),1,"complete once")
eq(api("InitOnceBeginInitialize","plpp").call(once,0,pend,ctx),1,"begin again")
eq([pend.unpack("V")[0],ctx.unpack("V")[0]],[0,0x1230],"done with context")
sl="\xff"*8
api("InitializeSListHead","p").call(sl)
eq(sl,"\0"*8,"slist zeroed")
m=api("CreateMutexA","plp").call(0,1,"CrySirrorMutex")
eq(m!=0 && last.call==0,true,"mutex created")
m2=api("CreateMutexA","plp").call(0,0,"CrySirrorMutex")
eq(last.call,183,"mutex exists")
eq(api("WaitForSingleObject","ll").call(m,0),0,"owned mutex recursion")
eq(api("ReleaseMutex","l").call(m),1,"release 1")
eq(api("ReleaseMutex","l").call(m),1,"release 2")
eq(api("ReleaseMutex","l").call(m),0,"not owner")
eq(last.call,288,"mutex not owned")
om=api("OpenMutexA","llp").call(0x1f0001,0,"CrySirrorMutex")
eq(om!=0,true,"OpenMutex")
eq(api("OpenEventA","llp").call(0x1f0003,0,"CrySirrorMutex"),0,"kind mismatch")
eq(last.call,6,"kind mismatch error")
[m,m2,om].each{|x| api("CloseHandle","l").call(x)}
sem=api("CreateSemaphoreA","pllp").call(0,1,2,0)
eq(api("WaitForSingleObject","ll").call(sem,0),0,"semaphore take")
eq(api("WaitForSingleObject","ll").call(sem,0),258,"semaphore empty")
prev=[9].pack("V")
eq(api("ReleaseSemaphore","llp").call(sem,2,prev),1,"semaphore release")
eq(prev.unpack("V")[0],0,"previous count")
eq(api("ReleaseSemaphore","llp").call(sem,1,prev),0,"over max")
eq(last.call,298,"too many posts")
api("CloseHandle","l").call(sem)
# FormatMessage
buf="\0"*256
fm=api("FormatMessageA","llllplp")
n=fm.call(0x1000,0,2,0,buf,256,0)
eq(at(buf,0,n),"The system cannot find the file specified.\r\n","system message")
eq(fm.call(0x1000,0,2,0x411,buf,256,0),0,"no Japanese messages")
eq(last.call,1815,"language not found")
args=[123, 0xff].pack("V2")
n=fm.call(0x400|0x2000,"Value %1!05d! hex %2!#x!%n%%done%0ignored",0,0,buf,256,args)
eq(at(buf,0,n),"Value 00123 hex 0xff\r\n%done","inserts")
n=fm.call(0x400|0x200,"keep %1 and %2",0,0,buf,256,0)
eq(at(buf,0,n),"keep %1 and %2","ignore inserts")
outp=[0].pack("V")
n=fm.call(0x1000|0x100,0,5,0,outp,0,0)
eq(cmp.call(outp.unpack("V")[0],"Access is denied.\r\n\0",20),0,"allocated message")
eq(api("LocalFree","l").call(outp.unpack("V")[0]),0,"free message buffer")
eq(fm.call(0x1000,0,2,0,buf,5,0),0,"short message buffer")
eq(last.call,122,"message buffer")
wb="\0"*128
n=api("FormatMessageW","llllplp").call(0x1000,0,87,0,wb,64,0)
eq(at(wb,0,n*2),w("The parameter is incorrect.\r\n"),"wide system message")
# Name-level file operations
File.open("probe-a.txt","wb"){|f| f.write("abc")}
eq(api("MoveFileA","pp").call("probe-a.txt","probe-b.txt"),1,"move")
eq(File.exist?("probe-a.txt"),false,"source moved")
eq(File.open("probe-b.txt","rb"){|f| f.read},"abc","moved data")
File.open("probe-c.txt","wb"){|f| f.write("x")}
eq(api("MoveFileA","pp").call("probe-b.txt","probe-c.txt"),0,"move onto existing")
eq(last.call,183,"exists")
eq(api("SetFileAttributesA","pl").call("probe-b.txt",1|2),1,"set attributes")
eq(api("GetFileAttributesA","p").call("probe-b.txt"),3,"read-only hidden")
eq(api("DeleteFileA","p").call("probe-b.txt"),0,"read-only delete")
eq(last.call,5,"read-only access denied")
eq(api("SetFileAttributesA","pl").call("probe-b.txt",0x80),1,"normal")
eq(api("GetFileAttributesA","p").call("probe-b.txt"),0x80,"FILE_ATTRIBUTE_NORMAL")
eq(api("DeleteFileA","p").call("probe-b.txt"),1,"delete")
eq(File.exist?("probe-b.txt"),false,"deleted")
eq(api("DeleteFileA","p").call("probe-b.txt"),0,"delete missing")
eq(last.call,2,"delete missing error")
eq(api("DeleteFileW","p").call(w("Game.ini")+"\0\0"),0,"original file")
eq(last.call,5,"originals are read-only")
open=api("CreateFileA","pllplll")
fh=open.call("probe-c.txt",0xc0000000,0,0,3,0x80,0)
info="\0"*52
eq(api("GetFileInformationByHandle","lp").call(fh,info),1,"handle info")
eq(at(info,36,4).unpack("V")[0],1,"size low")
eq(at(info,40,4).unpack("V")[0],1,"links")
ft=[0x01d00000_00000000].pack("Q") rescue ft=[0,0x01d00000].pack("V2")
eq(api("SetFileTime","lppp").call(fh,0,0,ft),1,"set write time")
c="\0"*8; a="\0"*8; m="\0"*8
eq(api("GetFileTime","lppp").call(fh,c,a,m),1,"get times")
eq(m,ft,"write time stored")
eq(api("LockFile","lllll").call(fh,0,0,1,0),1,"lock")
fh2=open.call("probe-c.txt",0x80000000,3,0,3,0x80,0)
eq(fh2,0xffffffff,"share mode denies second open")
eq(api("UnlockFile","lllll").call(fh,0,0,1,0),1,"unlock")
eq(api("UnlockFile","lllll").call(fh,0,0,1,0),0,"unlock twice")
eq(last.call,158,"not locked")
map=api("CreateFileMappingA","lplllp").call(fh,0,2,0,0,"CrySirrorMap")
eq(map!=0,true,"file mapping")
eq(api("CloseHandle","l").call(map),1,"close mapping")
eq(api("CloseHandle","l").call(fh),1,"close file")
of="\0"*136
hf=api("OpenFile","ppl").call("probe-c.txt",of,0x4000)
eq(hf,1,"OF_EXIST")
eq(at(of,0,2).unpack("C2"),[136,1],"OFSTRUCT header")
eq(api("OpenFile","ppl").call("absent.txt",of,0),0xffffffff,"OpenFile missing")
eq(at(of,2,2).unpack("v")[0],2,"OFSTRUCT error")
eq(api("OpenFile","ppl").call("probe-c.txt",of,0x200),1,"OF_DELETE")
eq(File.exist?("probe-c.txt"),false,"OpenFile deleted")
spc="\0"*4; bps="\0"*4; fr="\0"*4; tot="\0"*4
eq(api("GetDiskFreeSpaceA","ppppp").call("C:\\",spc,bps,fr,tot),1,"disk space")
eq(bps.unpack("V")[0],512,"bytes per sector")
# Pipes
r="\0"*4; wr="\0"*4
eq(api("CreatePipe","ppll").call(r,wr,0,0),1,"pipe")
r=r.unpack("V")[0]; wr=wr.unpack("V")[0]
n="\0"*4
eq(api("WriteFile","lplpp").call(wr,"hello",5,n,0),1,"pipe write")
pk="\0"*2; total="\0"*4
eq(api("PeekNamedPipe","lplppp").call(r,pk,2,n,total,0),1,"peek")
eq([pk,total.unpack("V")[0]],["he",5],"peek data")
rb="\0"*8
eq(api("ReadFile","lplpp").call(r,rb,8,n,0),1,"pipe read")
eq(at(rb,0,n.unpack("V")[0]),"hello","pipe data")
api("CloseHandle","l").call(wr)
eq(api("ReadFile","lplpp").call(r,rb,8,n,0),0,"broken pipe")
eq(last.call,109,"broken pipe error")
api("CloseHandle","l").call(r)
# Resources and version info come from Game.exe; the probe project has none.
eq(api("FindResourceA","lll").call(0,1,16),0,"no image resources")
eq(api("GetFileVersionInfoSizeA","pp","l","version").call("Game.exe",n),0,"no version resource")
# COM
eq(api("CoInitialize","l","l","ole32").call(0),0,"CoInitialize S_OK")
eq(api("CoInitialize","l","l","ole32").call(0),1,"CoInitialize S_FALSE")
ppv=[1].pack("V")
eq(api("CoCreateInstance","lllll","l","ole32").call(0,0,1,0,ppv),0x80040154,"class not registered")
api("CoUninitialize","","v","ole32").call
api("CoUninitialize","","v","ole32").call
# Integer results are signed, as Ruby's Win32API returns them.
miss=Win32API.new("kernel32","FindFirstFileA","pp","l").call("no-such-*.zzz","\0"*320)
raise "INVALID_HANDLE_VALUE must be -1, got #{miss}" unless miss==-1
raise "unsigned form" unless Win32API.new("kernel32","GetStdHandle","l","L").call(5)==-1
raise "signed int form" unless Win32API.new("kernel32","GetStdHandle","l","i").call(5)==-1
File.open("win32-result.txt","wb"){|f| f.write("passed")}
loop { Graphics.update }
