# SPDX-License-Identifier: MPL-2.0
# Original compatibility fixture. Uses only RGSS interfaces in its scene loop.
a=8
raise "eval scope" unless eval("a+3")==11
raise "wrong script order" unless $orchard_order == [9,1,5]
version=$orchard_profile
ext=["rxdata","rvdata","rvdata2"][version-1]
ref=load_data("Data/Reference."+ext)
raise "reference stream" unless ref[0]==version && ref[2]==[-124,-123,-1,0,122,123,65536] && ref[3][:first].equal?(ref[3][:second]) && ref.equal?(ref[4])
jp="日本語"
if version==3
  raise "UTF-8" unless jp.length==3 && jp.bytesize==9 && jp[0]=="日" && jp.encoding.name=="UTF-8"
  f=Fiber.new{Fiber.yield 11; 29}
  raise "Fiber resume" unless f.resume==11 && f.resume==29
else
  raise "old byte strings" unless jp.length==9 && jp[0]==230 && jp[-1]==158 && jp[0,3]=="日"
end
seed=Bitmap.new("Graphics/Pictures/Seed")
raise "decoded PNG" unless seed.width==2 && seed.height==1 && seed.get_pixel(0,0)==Color.new(210,176,82,255) && seed.get_pixel(1,0).alpha==0
pic=Bitmap.new(3,2)
pic.set_pixel(1,0,Color.new(47,95,200))
copy=Bitmap.new(2,2)
copy.fill_rect(copy.rect,Color.new(200,50,40))
copy.blt(-1,0,pic,pic.rect)
raise "clipped pixel" unless copy.get_pixel(0,0).red==47 && copy.get_pixel(1,0).red==200
version==1 ? copy.fill_rect(0,0,1,1,Color.new(0,0,0,0)) : copy.clear_rect(0,0,1,1)
raise "alpha clearing" unless copy.get_pixel(0,0).alpha==0
duplicate=copy.dup;duplicate.set_pixel(1,1,Color.new(3,5,7))
raise "bitmap independent copy" if copy.get_pixel(1,1)==duplicate.get_pixel(1,1)
duplicate.dispose;copy.dispose;pic.dispose
save_data(ref,"MarshalRoundtrip.dat")
begin
  File.open("MarshalRoundtrip.dat","wb"){|io|Marshal.dump(proc{},io)}
rescue TypeError
end
again=load_data("MarshalRoundtrip.dat");raise "transactional slot" unless again.equal?(again[4]) && again[3][:first].equal?(again[3][:second])

class OrchardVisit
  attr_accessor :position,:visits
end
save="Save01."+ext
w,h=Graphics.width,Graphics.height
bg=Sprite.new; bg.bitmap=Bitmap.new(w,h)
panel=bg.bitmap
panel.fill_rect(panel.rect,Color.new(18,37,43))
panel.fill_rect(24,24,w-48,h-48,Color.new(37,72,66))
panel.fill_rect(24,24,8,h-48,Color.new(195,158,74))
panel.stretch_blt(Rect.new(w-74,h-76,40,20),seed,seed.rect)
seed.dispose
# A small authored windowskin atlas makes frame/cursor/contents composition visible.
skin=Bitmap.new(version==1 ? 192 : 128,128)
sx=version==1 ? 128 : 64
skin.fill_rect(0,0,sx,sx,Color.new(30,54,61))
skin.fill_rect(sx,0,64,64,Color.new(173,151,91))
skin.fill_rect(sx+10,10,44,44,Color.new(53,96,83))
skin.fill_rect(sx,64,32,32,Color.new(100,118,68,200))
window=Window.new
window.x=47;window.y=54;window.width=w-94;window.height=156;window.windowskin=skin
window.contents=Bitmap.new(w-126,125)
window.contents.font.size=36
window.contents.draw_text(8,4,w-160,55,"ORCHARD GATE")
window.contents.font.size=22
window.contents.draw_text(8,70,w-160,40,File.exist?(save) ? "Continue" : "New Game")
window.cursor_rect.set(3,68,148,42)
Audio.bgm_play("Audio/BGM/Orchard",50,100)
scene=:title
visit=nil
actor=nil
viewport=nil
async_key=Win32API.new("user32","GetAsyncKeyState","i","i")
key_state=Win32API.new("user32","GetKeyState","i","i")
raise "initial right key" unless async_key.call(0x27)==0
age=0
map=nil
tilemap=nil
loop do
  Graphics.update
  Input.update
  if scene==:title && Input.trigger?(Input::C)
    if File.exist?(save)
      File.open(save,"rb"){|f| head=Marshal.load(f);raise "slot header" unless head==:orchard;visit=Marshal.load(f);raise "slot trailer" unless f.eof?}
      raise "restored position" unless visit.position==5 && visit.visits==1
    else
      visit=OrchardVisit.new;visit.position=0;visit.visits=0
    end
    Graphics.freeze
    panel.fill_rect(panel.rect,Color.new(29,61,53))
    window.dispose;window.contents.dispose;skin.dispose
    if version>=2
      # A frozen title is on screen; the snapshot must instead see the new map.
      snap=Graphics.snap_to_bitmap
      raise "detached map snapshot" unless snap.width==w && snap.height==h && snap.get_pixel(48,55)==Color.new(29,61,53)
      snap.set_pixel(1,1,Color.new(245,230,77))
      raise "independent snapshot" if panel.get_pixel(1,1)==snap.get_pixel(1,1)
      snap.dispose
    end
    panel.draw_text(40,10,440,55,"EAST ORCHARD")
    viewport=Viewport.new(40,74,12*32,8*32)
    tilemap=Tilemap.new(viewport)
    atlas=Bitmap.new(256,32)
    [Color.new(55,102,70),Color.new(64,116,80),Color.new(131,109,73),Color.new(151,79,43)].each_with_index do |color,i|
      atlas.fill_rect(i*32,0,32,32,Color.new(37,70,55))
      atlas.fill_rect(i*32+1,1,30,30,color)
    end
    map=load_data("Data/Map001."+ext)
    raise "map object graph" unless map.is_a?(RPG::Map) && map.events[1].is_a?(RPG::Event)
    tilemap.map_data=map.data
    highlight=Table.new(map.width,map.height)
    highlight[6,2]=0xf40
    tilemap.flash_data=highlight
    autotile=Bitmap.new(version==1 ? 96 : 512,128)
    8.times{|row|6.times{|col|autotile.fill_rect(col*16,row*16,16,16,Color.new(30+col*25,40+row*15,96))}}
    if version==1
      tilemap.tileset=atlas;tilemap.autotiles[0]=autotile
    else
      tilemap.bitmaps[4]=atlas;tilemap.bitmaps[1]=autotile
      col=version==2 ? 7 : 1
      edge_id=2816+48*col+46
      if version==3
        tilemap.flags=Table.new(8192)
        tilemap.flags[edge_id]=128
      end
      autotile.fill_rect(col*64,48,64,16,Color.new(129,89,50))
      autotile.fill_rect(col*64,80,64,16,Color.new(183,122,75))
      map.data[8,4,1]=edge_id
    end
    actor=Sprite.new(viewport)
    actor.bitmap=Bitmap.new(36,30)
    actor.bitmap.fill_rect(4,2,20,26,Color.new(245,208,103))
    actor.src_rect=Rect.new(2,0,24,30)
    actor.x=visit.position*32;actor.y=3*32
    actor.z=2
    Graphics.transition(6)
    scene=:map
    panel.draw_text(40,h-66,w-80,44,"Restored at east gate") if visit.visits>0
  elsif scene==:map
    tilemap.update
    if Input.press?(Input::RIGHT)
      age+=1
      raise "scoped right key held" unless key_state.call(0x27)==-32768
      if age==1
        raise "scoped right key rising edge" unless async_key.call(0x27)==-32767 && async_key.call(0x27)==-32768
      end
      first,step=version==1 ? [16,4] : [24,6]
      expected=(age==1 || (age>=first && (age-first)%step==0))
      raise "repeat cadence #{age}" unless Input.repeat?(Input::RIGHT)==expected
      raise "trigger edge #{age}" unless Input.trigger?(Input::RIGHT)==(age==1)
      if expected
        visit.position=[visit.position+1,5].min
        actor.x=visit.position*32
      end
    end
    if Input.trigger?(Input::C) && visit.position==map.events[1].x && visit.visits==0
      Audio.se_play("Audio/BGM/Orchard",75,120)
      command=map.events[1].pages[0].list[0]
      raise "event operation" unless command.code==122 && command.indent==0 && command.parameters[0,4]==[1,1,1,0]
      visit.visits+=command.parameters[4]
      File.open(save,"wb"){|f|Marshal.dump(:orchard,f);Marshal.dump(visit,f)}
      panel.draw_text(40,h-66,w-80,44,"East gate opened - saved")
    end
  end
end
