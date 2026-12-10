# SPDX-License-Identifier: MPL-2.0
# Author-owned fixtures. The system Ruby only writes reference Marshal/zlib input.
require "fileutils"
require "zlib"
require "json"
# Data-only reference objects for Marshal. No RGSS VM or game code is needed to author them.
module RPG
  class Actor;attr_accessor :name;end
  class Map; attr_accessor :width,:height,:data,:events;end
  class Event; attr_accessor :id,:x,:y,:pages;class Page;attr_accessor :list,:trigger;end;end
  class EventCommand; attr_accessor :code,:parameters,:indent;end
end
class Table
  def initialize(w,h,z,cells); @w,@h,@z,@cells=w,h,z,cells;end
  def _dump(_);[3,@w,@h,@z,@cells.size].pack("V5")+@cells.pack("v*");end
end
root=ARGV.fetch(0)
[["XP","rxdata","RGSS104E.dll"],["VX","rvdata","RGSS202E.dll"],["Ace","rvdata2","System\\RGSS301.dll"]].each_with_index do |(name,ext,dll),i|
  dir=File.join(root,name)
  data=File.join(dir,"Data")
  FileUtils.mkdir_p(data)
  File.binwrite(File.join(dir,"Game.ini"),"[Game]\r\nLibrary=#{dll}\r\nScripts=Data\\Scripts.#{ext}\r\nTitle=Orchard Gate\r\n")
  actor=RPG::Actor.new;actor.name="Nora";File.binwrite(File.join(data,"ActorFixture"),Marshal.dump(actor))
  map=RPG::Map.new;map.width=12;map.height=8;layers=i==2 ? 4 : 3
  base=i==0 ? 384 : 1536
  cells=Array.new(12*8*layers,0)
  8.times{|row|12.times{|col|cells[row*12+col]=base+(row==3 ? (col==5 ? 3 : 2) : (row+col)%2)}}
  cells[0]=(i==0 ? 48 : 2816)+18
  if i==2
    # A diagonal shadow, region high bits and an upper tile over a full shadow.
    cells[3*96+1]=0x1209
    cells[3*96+2]=15
    cells[2*96+2]=base+3
  end
  map.data=Table.new(12,8,layers,cells)
  event=RPG::Event.new;event.id=1;event.x=5;event.y=3
  page=RPG::Event::Page.new;page.trigger=0
  command=RPG::EventCommand.new;command.code=122;command.indent=0;command.parameters=[1,1,1,0,1]
  page.list=[command];event.pages=[page];map.events={1=>event}
  File.binwrite(File.join(data,"Map001."+ext),Marshal.dump(map))
  audio=File.join(dir,"Audio","BGM");FileUtils.mkdir_p(audio)
  pictures=File.join(dir,"Graphics","Pictures");FileUtils.mkdir_p(pictures)
  # Two known RGBA texels, including hidden RGB under zero alpha.
  chunk=lambda{|kind,bytes|[bytes.bytesize].pack("N")+kind+bytes+[Zlib.crc32(kind+bytes)].pack("N")}
  header=[2,1,8,6,0,0,0].pack("NNC5")
  scan=[0,210,176,82,255,59,108,205,0].pack("C*")
  png="\x89PNG\r\n\x1A\n".b+chunk.call("IHDR",header)+chunk.call("IDAT",Zlib.deflate(scan))+chunk.call("IEND","")
  File.binwrite(File.join(pictures,"Seed.png"),png)
  rate=22050;samples=Array.new(11025){|j|(Math.sin(j*2*Math::PI*440/rate)*8192).to_i}.pack("s<*")
  fmt=[1,1,rate,rate*2,2,16].pack("vvVVvv")
  File.binwrite(File.join(audio,"Orchard.wav"),"RIFF"+[36+samples.bytesize].pack("V")+"WAVEfmt "+[16].pack("V")+fmt+"data"+[samples.bytesize].pack("V")+samples)
  # IDs intentionally out of numeric order. Binary Strings model the old archive.
  entries=[["Prelude","$orchard_profile = #{i+1}\n$orchard_order = [9]\nraise 'live table ids' unless $RGSS_SCRIPTS[1][0]==2 && $RGSS_SCRIPTS[1][2].unpack('C')[0]==120\n$RGSS_SCRIPTS[1][3] += \"\\n$orchard_order << 5\"\n"],["日本語","$orchard_order << 1\n"],["Ruby profile",File.binread(File.join(__dir__,"ruby_profile.rb"))+"\n"+File.binread(File.join(__dir__,"original_api.rb"))],["Orchard",File.binread(File.join(__dir__,"orchard.rb"))]]
  entries=entries.each_with_index.map{|(label,source),j|[[99,2,78,65][j],i==2 ? label : label.b,Zlib.deflate(source)]}
  File.binwrite(File.join(data,"Scripts.#{ext}"),Marshal.dump(entries))
  same="orchard".b
  fixture=[i+1,"日本語",[-124,-123,-1,0,122,123,65536],{:first=>same,:second=>same}]
  fixture[1]=fixture[1].b if i<2
  fixture << fixture
  fixture << [String,Enumerable,String]
  File.binwrite(File.join(data,"Reference.#{ext}"),Marshal.dump(fixture))
end
# Reserve host frames for the Ruby oracle checks before the first UI input.
def track(root,name,events)
  File.write(File.join(root,name),JSON.pretty_generate(events.map{|frame,down,pulse|{frame:frame+120,down:down,pressed:pulse}}))
end
track(root,"new.json",[[80,["enter"],["enter"]],[89,[],[]],[105,["right"],["right"]],[185,[],[]],[200,["enter"],["enter"]],[209,[],[]]])
track(root,"load.json",[[80,["enter"],["enter"]],[90,[],[]]])
