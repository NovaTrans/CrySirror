# SPDX-License-Identifier: MPL-2.0
# Package only the files created by make.rb to exercise mounted readers.
require "fileutils"
root=ARGV.fetch(0)
def key_next(k);(k*7+3)&0xffffffff;end
def payload(bytes,key)
  bytes.bytes.each_slice(4).map do |s|
    block=(s+[0,0,0]).first(4).pack("C*").unpack1("V")
    out=[block^key].pack("V").byteslice(0,s.length)
    key=key_next(key);out
  end.join
end
[["XP","rgssad"],["VX","rgss2a"],["Ace","rgss3a"]].each do |game,ext|
  dir=File.join(root,game)
  out=File.join(root,game+"-packed");FileUtils.mkdir_p(out);FileUtils.cp(File.join(dir,"Game.ini"),out)
  entries=Dir.chdir(dir){Dir["**/*"].select{|p|File.file?(p) && p!="Game.ini"}.sort.map{|p|[p.tr("/","\\"), File.binread(p)]}}
  archive=if game!="Ace"
    key=0xDEADCAFE;result="RGSSAD\x00\x01".b
    entries.each do |name,bytes|
      result << [name.bytesize^key].pack("V");key=key_next(key)
      name.bytes.each{|b|result << (b^(key&255));key=key_next(key)}
      result << [bytes.bytesize^key].pack("V");key=key_next(key)
      result << payload(bytes,key)
    end
    result
  else
    seed=3;key=seed*9+3;result="RGSSAD\x00\x03".b+[seed].pack("V")
    offset=12+entries.sum{|name,_|16+name.bytesize}+4
    data="".b
    entries.each_with_index do |(name,bytes),i|
      stream_key=i+123
      result << [offset,bytes.bytesize,stream_key,name.bytesize].map{|v|v^key}.pack("V*")
      result << name.bytes.each_with_index.map{|b,j|b^((key>>(8*(j%4)))&255)}.pack("C*")
      data << payload(bytes,stream_key);offset+=bytes.bytesize
    end
    result+[key].pack("V")+data
  end
  File.binwrite(File.join(out,"Game."+ext),archive)
end
