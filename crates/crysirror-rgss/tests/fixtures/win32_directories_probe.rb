# SPDX-License-Identifier: MPL-2.0
def api(name, args)
  Win32API.new("kernel32",name,args,"l")
end
def eq(got,want,label)
  raise "#{label}: #{got.inspect} expected #{want.inspect}" unless got==want
end
def w(s)
  (s.unpack("C*")+[0]).pack("v*")
end
last=api("GetLastError","")
get=api("GetCurrentDirectoryA","lp")
setw=api("SetCurrentDirectoryW","p")
set=api("SetCurrentDirectoryA","p")
mk=api("CreateDirectoryA","pp")
del=api("RemoveDirectoryA","p")
drive=api("GetDriveTypeA","p")
out="?"*128
eq(get.call(0,0),4,"root capacity")
eq(get.call(4,out),3,"initial cwd")
eq(out.byteslice(0,5),"C:\\\0?","initial root")
eq(api("GetLogicalDrives","").call,4,"mounted C drive")
eq(drive.call(nil),3,"current volume")
eq(drive.call("Q:\\"),1,"unmounted volume")
eq(drive.call(""),1,"empty input")
eq(api("GetDriveTypeW","p").call(w("C:")),3,"C relative")
eq(api("GetWindowsDirectoryA","pl").call(out,128),10,"windows dir")
eq(out.byteslice(0,11),"C:\\Windows\0","virtual Windows directory")
eq(api("GetSystemDirectoryA","pl").call(out,128),19,"system dir")
eq(out.byteslice(0,20),"C:\\Windows\\System32\0","virtual system directory")
eq(setw.call(w("C:\\windows")),1,"enter Windows")
addr=api("VirtualAlloc","llll").call(0,4096,0x3000,4)
cmp=Win32API.new("vcruntime140","memcmp","ppl","i")
fa=api("GetFullPathNameA","plpp")
fw=api("GetFullPathNameW","plpp")
cases=[["../data/file","C:\\data\\file","file"],["file","C:\\windows\\file","file"]]
# FULL_PATH_REFERENCE
cases.each do |src,expected,tail|
  [[fa,src,expected+"\0",1],[fw,w(src),w(expected),2]].each do |fn,input,encoded,width|
    ptr="????"
    eq(fn.call(input,512,addr+1,ptr),expected.size,src)
    eq(cmp.call(addr+1,encoded,encoded.bytesize),0,"path bytes #{src}")
    dest=tail ? addr+1+(expected.size-tail.size)*width : 0
    eq(ptr.unpack("V")[0],dest,"filename address #{src}")
  end
end
short="????"
eq(fa.call("a",2,out,short),13,"small A")
eq(short,"????","short ANSI leaves pointer")
eq(fw.call(w("a"),2,out,short),13,"small W")
eq(short.unpack("V")[0],0,"short W pointer reset")
# CP932 contains a separator-valued trail byte in the filename and parent.
kanji=[0x95,0x5c].pack("C*")
ptr="????"
eq(fa.call(kanji+"\\"+kanji,64,addr,ptr),16,"CP932 length")
eq(ptr.unpack("V")[0],addr+14,"CP932 filepart offset")
eq(cmp.call(addr+14,kanji+"\0",3),0,"CP932 filename")
eq(api("VirtualFree","lll").call(addr,0,0x8000),1,"release guest memory")
eq(set.call("system32"),1,"enter virtual nested directory")
eq(set.call("\\"),1,"root")
eq(mk.call("outer",0),1,"create saved directory")
eq(api("CreateDirectoryW","pp").call(w("outer/child"),0),1,"create nested")
eq(setw.call(w("outer/child")),1,"set cwd W")
eq(api("GetCurrentDirectoryW","lp").call(64,out),14,"wide current size")
eq(out.byteslice(0,30),w("C:\\outer\\child"),"wide current bytes")
eq(mk.call(".",0),0,"existing directory")
eq(last.call,183,"already exists")
eq(del.call("."),0,"deny current")
eq(last.call,32,"share violation on current")
eq(set.call("absent"),0,"missing leaf")
eq(last.call,2,"missing leaf error")
eq(set.call("absent/inner"),0,"missing parent")
eq(last.call,3,"missing parent error")
eq(drive.call("."),3,"valid current directory")
eq(drive.call("absent"),1,"absent on mounted C")
eq(api("WritePrivateProfileStringA","pppp").call("a","b","17",".\\state.ini"),1,"relative profile")
eq(api("GetPrivateProfileIntA","pplp").call("a","b",0,"C:\\outer\\child\\state.ini"),17,"same file via absolute path")
eq(api("WritePrivateProfileStringA","pppp").call("a","b","41","global.ini"),1,"bare INI")
eq(api("GetPrivateProfileIntA","pplp").call("a","b",0,"C:\\Windows\\global.ini"),41,"system-relative INI")
open=api("CreateFileA","pllplll")
handle=open.call("state.ini",0x80000000,3,0,3,0,0)
raise "relative CreateFile #{last.call}" if handle==0xffffffff
eq(api("CloseHandle","l").call(handle),1,"close")
data=File.open("state.ini","rb"){|f| f.read}
eq(data.include?("b=17"),true,"Ruby reads Win32 relative file")
eq(Dir.glob("*.ini"),["state.ini"],"Ruby directory shares cwd")
eq(set.call("state.ini"),0,"file as directory")
eq(last.call,267,"not directory")
eq(File.exist?("."),true,"Ruby sees current directory")
eq(File.directory?("."),true,"Ruby directory predicate")
eq(File.directory?("state.ini"),false,"Ruby distinguishes the file")
eq(File.exist?("no*match"),false,"Ruby invalid filename predicate")
eq(File.mtime("state.ini").to_i,File.mtime("C:/outer/child/state.ini").to_i,"Ruby timestamp follows cwd")
eq(set.call(".."),1,"parent")
eq(File.directory?("child"),true,"Ruby sees directory in new cwd")
eq(del.call("child"),0,"nonempty")
eq(last.call,145,"nonempty error")
File.delete("child/state.ini")
eq(api("RemoveDirectoryW","p").call(w("child")),1,"empty dir remove")
eq(set.call(".."),1,"return root")
eq(del.call("OUTER"),1,"case insensitive removal")
eq(File.exist?("outer/child/state.ini"),false,"relative file removed")
eq(set.call("Q:\\"),0,"disallow unmapped drive")
eq(set.call("\\\\server\\share"),0,"unmounted share")
File.open("win32-result.txt","wb"){|f| f.write("passed")}
loop { Graphics.update }
