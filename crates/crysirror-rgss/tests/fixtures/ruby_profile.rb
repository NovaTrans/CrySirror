# coding: UTF-8
# SPDX-License-Identifier: MPL-2.0
# Run this identical section in MRI 1.8.1, MRI 1.9.2 and each RGSS project.
s="日本語"
r=[s.size,s.length,s.unpack("C*"),s[0,3].unpack("C*"),s[-3,3].unpack("C*")]
if s[0].is_a?(Integer)
  r << [s[0],s[-1],s[3..5].unpack("C*"),s[99]]
  r << ("" << 230 << 151 << 165).unpack("C*")
  begin
    "" << 256
  rescue TypeError
    r << "byte-range"
  end
else
  r << [s[0].unpack("C*"),s[-1].unpack("C*"),s.encoding.name]
  raw=s.dup.force_encoding("ASCII-8BIT")
  r << [raw.encoding.name,raw.size,raw[0].unpack("C*")]
  bad=[255].pack("C*")
  r << [s.valid_encoding?,s.ascii_only?,bad.force_encoding("UTF-8").valid_encoding?,bad.force_encoding("ASCII-8BIT").valid_encoding?,bad.force_encoding("US-ASCII").valid_encoding?]
  basic="hello".force_encoding("US-ASCII"); restored=Marshal.load(Marshal.dump(basic))
  r << [basic.encoding.name,restored.encoding.name,restored.valid_encoding?]
  f=Fiber.new { n=Fiber.yield(17); n+3 }
  r << [f.resume,f.resume(4)]
end
# Parse the same section, and compile an expression at runtime in its lexical scope.
flag=true
chars=[?A, ?\t, ?\xE9, ?\377, ??, (flag ? ?B : ?C), eval("flag ? ?D : ?E")]
r << chars.map{|c| c.is_a?(Integer) ? c : c.unpack("C*")}
r << [ %q(?A), /[?A]/ =~ "A", "?A#{?A.is_a?(Integer) ? 1 : 2}" ]
if s[0].is_a?(Integer)
  r << eval([63,255].pack("C*"))
end
# Original file primitives used by Ruby save plug-ins to patch headers.
path="PrivateIo.bin"
File.open(path,"wb+") do |io|
  io.write([255,1,2,3].pack("C*"))
  io.seek(1,File::SEEK_SET)
  io.write("A")
  io.seek(3,File::SEEK_END)
  io.write("B")
  io.rewind
  r << io.read.unpack("C*")
  r << [io.pos,io.read(1),io.read(0)]
end
File.open(path,"r+b"){|io|io.pos=2;io.write("C");r << io.tell}
File.open(path,"ab+") do |io|
  r << [io.pos,io.read(1).nil?]
  io.rewind
  io.write("D")
  io.seek(-1,File::SEEK_CUR)
  r << [io.pos,io.read]
  begin
    io.seek(-100)
  rescue Errno::EINVAL
    r << "negative position"
  end
end
# Simple numeric output has identical formatting in 1.8 and 1.9.
File.open("RubyProfile.txt","wb"){|io|io.write(r.inspect)}
