# SPDX-License-Identifier: MPL-2.0
# The host Ruby wrote this typed record. Scripts can reopen its real class.
class RPG::Actor
  def fixture_actor_name; name; end
end
actor=load_data("Data/ActorFixture")
raise "typed actor" unless actor.is_a?(RPG::Actor) && actor.fixture_actor_name=="Nora"
if $rgss_version==3
  raise "actor superclass" unless actor.is_a?(RPG::BaseItem)
  parallel=RPG::CommonEvent.allocate;parallel.trigger=2
  raise "event trigger" unless parallel.parallel? && !parallel.autorun?
end

new_actor=RPG::Actor.new
raise "actor identity" unless [new_actor.id,new_actor.class_id,new_actor.initial_level,new_actor.name]==[0,1,1,""]
if $rgss_version==3
  raise "actor equipment" unless new_actor.max_level==99 && new_actor.equips==[0,0,0,0,0] && new_actor.features==[]
  new_actor.equips[0]=37
  raise "shared actor inventory" unless RPG::Actor.new.equips[0]==0
else
  levels=[0,1,2,4,99].map{|level|(0..5).map{|stat|new_actor.parameters[stat,level]}}
  if $rgss_version==1
    expected=[[550,550,55,55,55,55],[600,600,60,60,60,60],[700,700,70,70,70,70],[5450,5450,545,545,545,545]]
    raise "XP equipment flags" unless new_actor.final_level==99 && new_actor.weapon_fix==false && new_actor.armor4_id==0
  else
    expected=[[450,90,16,16,22,22],[500,100,17,17,25,25],[600,120,20,20,30,30],[5350,1070,138,138,267,267]]
    raise "VX equipment flags" unless new_actor.fix_equipment==false && new_actor.pharmacology==false && new_actor.armor4_id==0
  end
  File.open("ActorParameters.bin","wb"){|io|io.write(new_actor.parameters._dump(0).byteslice(20,1200))}
  raise "actor parameter curves" unless levels==[[0,0,0,0,0,0]]+expected
  raise "actor parameter table restore" unless Marshal.load(Marshal.dump(new_actor)).parameters[5,99]==levels[-1][-1]
end

job=RPG::Class.new
learning=RPG::Class::Learning.new
raise "job identity" unless job.learnings==[] && [learning.level,learning.skill_id]==[1,1]
if $rgss_version==3
  exp=[1,2,10,50,99].map{|lv|job.exp_for_level(lv)}
  raise "job experience" unless exp==[0,50,5296,529492,2547133]
  features=job.features.map{|f|[f.code,f.data_id,f.value]}
  raise "job starting traits" unless features==[[23,0,1],[22,0,0.95],[22,1,0.05],[22,2,0.04],[41,1,0],[51,1,0],[52,1,0]]
  File.open("ClassParameters.bin","wb"){|io|io.write(job.params._dump(0).byteslice(20,1600))}
  raise "job learning note" unless learning.note==""
else
  raise "job equipment" unless job.weapon_set==[] && job.armor_set==[] && job.position==0
  job.element_ranks[0]=4
  raise "independent status ranks" unless job.state_ranks[0]==0 && job.state_ranks.xsize==1
  raise "VX job skill labels" if $rgss_version==2 && [job.skill_name,job.skill_name_valid]!=["",false]
end

app_data=ENV["localappdata"]
raise "private application data" unless app_data=="LocalAppData" && FileTest.directory?(app_data) && ENV["HOME"].nil?
ENV["RGSS_FIXTURE"]="a"
raise "environment case folding" unless ENV["rgss_fixture"]=="a" && ENV.key?("Rgss_Fixture")
raise "environment deletion" unless ENV.delete("RGSS_FIXTURE")=="a" && ENV["RGSS_FIXTURE"].nil?
File.open(app_data+"/fixture.dat","wb"){|io|io.write("private")}
raise "private application data round trip" unless File.open(app_data+"/fixture.dat","rb"){|io|io.read}=="private"

# A class lookup override and an object link through a U record occur in
# real scripts. The graph must survive the exact same kind of round trip.
class FixtureInterpreter
  attr_reader :restored
  def class; nil; end
  def marshal_dump; [self,27]; end
  def marshal_load(data); @restored=data; end
end
copy=Marshal.load(Marshal.dump(FixtureInterpreter.new))
raise "user marshal graph" unless copy.restored[0].equal?(copy) && copy.restored[1]==27

if $rgss_version==1
  s=RPG::Sprite.new
  s.appear;8.times{s.update}
  raise "XP appearance ramp" unless s.opacity==128 && s.effect?
  8.times{s.update}
  raise "XP appearance completion" if s.effect?
  s.dispose
else
  image=Bitmap.new(3,1)
  image.gradient_fill_rect(image.rect,Color.new(0,0,0),Color.new(240,0,0))
  raise "gradient pixel centres" unless [0,1,2].map{|x|image.get_pixel(x,0).red}==[40,120,200]
  image.blur
  raise "repeat-edge blur" unless image.get_pixel(1,0).red==120 && image.get_pixel(0,0).red==66
  image.dispose
  spin=Bitmap.new(3,3);spin.set_pixel(2,1,Color.new(255,80,10,255))
  spin.radial_blur(180,2)
  raise "rotational samples" unless spin.get_pixel(1,0)==Color.new(128,40,5,128) && spin.get_pixel(1,2)==Color.new(128,40,5,128)
  raise "stale unrotated image" unless spin.get_pixel(2,1).alpha==0
  spin.fill_rect(spin.rect,Color.new(226,82,24,128))
  spin.radial_blur(0,1)
  raise "angular color/coverage" unless spin.get_pixel(1,1)==Color.new(113,41,12,128)
  spin.dispose
end
if $rgss_version==2
  ini=Win32API.new("kernel32","GetPrivateProfileStringA",%w(p p p p l p),"l")
  find=Win32API.new("user32","FindWindowA",%w(p p),"l")
  buffer="!"*20
  n=ini.call("Game","Title","",buffer,8,".\\Game.ini")
  raise "bounded INI result" unless n==7 && buffer.byteslice(0,9)=="Orchard\0!"
  raise "window identity" unless find.call("RGSS Player","Orchard Gate")==1 && find.call("RGSS Player","other")==0
  begin
    Win32API.new("user32","FindWindowA",%w(l l),"l")
    raise "unscoped plugin signature"
  rescue NotImplementedError
  end
end

if $rgss_version >= 2
  skill = RPG::Skill.new
  item = RPG::Item.new
  raise "database defaults" unless skill.scope==1 && item.scope==7 && item.consumable
  4.times do |i|
    item.occasion=i
    raise "occasion #{i}" unless [item.battle_ok?,item.menu_ok?]==[[true,true],[true,false],[false,true],[false,false]][i]
  end
  scopes = lambda{|predicate|(0..11).select{|i|skill.scope=i; skill.send(predicate)}}
  raise "all targets" unless scopes.call(:for_all?)==[2,8,10]
  raise "opposing targets" unless scopes.call(:for_opponent?)==(1..6).to_a
  raise "friendly targets" unless scopes.call(:for_friend?)==(7..11).to_a
  raise "dead targets" unless scopes.call(:for_dead_friend?)==[9,10]
  raise "self target" unless scopes.call(:for_user?)==[11]
  if $rgss_version == 2
    raise "VX single" unless scopes.call(:for_one?)==[1,3,4,7,9,11]
    raise "VX selection" unless scopes.call(:need_selection?)==[1,3,7,9]
    raise "VX multiple" unless scopes.call(:dual?)==[3] && scopes.call(:for_two?)==[5] && scopes.call(:for_three?)==[6]
    raise "VX random" unless scopes.call(:for_random?)==[4,5,6]
  else
    raise "Ace single" unless scopes.call(:for_one?)==[1,3,7,9,11]
    raise "Ace selection" unless scopes.call(:need_selection?)==[1,7,9]
    raise "Ace random" unless (0..11).map{|i|skill.scope=i;skill.number_of_targets}==[0,0,0,1,2,3,4,0,0,0,0,0]
    raise "Ace hit" unless (0..2).map{|i|skill.hit_type=i;[skill.certain?,skill.physical?,skill.magical?]}==[[true,false,false],[false,true,false],[false,false,true]]
    d=skill.damage
    raise "independent nested record" if d.equal?(item.damage)
    d.formula="a * 3 - b + v[1]"
    expected=[[true,false,false,false,false],[false,true,false,false,false],[false,false,true,false,false],
              [false,true,false,true,false],[false,false,true,true,false],[false,true,false,false,true],[false,false,true,false,true]]
    7.times do |i|
      d.type=i
      raise "damage type #{i}" unless [d.none?, d.to_hp?, d.to_mp?, d.recover?, d.drain?]==expected[i]
      raise "formula #{i}" unless d.eval(7,8,[0,4])==([3,4].include?(i) ? -17 : 17)
    end
    d.formula="b - a";raise "negative magnitude" unless d.eval(7,2,[])==0
    d.formula="raise 'bad formula'";raise "invalid formula" unless d.eval(7,2,[])==0
    w=RPG::Weapon.new; armor=RPG::Armor.new
    w.params=(1..8).to_a; armor.params=w.params.dup
    raise "equipment ranking" unless w.performance==44 && armor.performance==46
    raise "equipment defaults" unless w.features.map{|f|[f.code,f.data_id]}==[[31,1],[22,0]] && armor.etype_id==1
    effect=RPG::UsableItem::Effect.new(1,2,0.25,4)
    raise "effect fields" unless [effect.code,effect.data_id,effect.value1,effect.value2]==[1,2,0.25,4]
    anim=RPG::Animation.new
    raise "animation location" unless (0..3).map{|i|anim.position=i;anim.to_screen?}==[false,false,false,true]
    item.itype_id=2; raise "key item" unless item.key_item?
  end
end

if $rgss_version == 1
  owner=RPG::Sprite.new
  owner.collapse
  raise "collapse palette" unless owner.blend_type==1 && owner.color.to_a==[255,64,64,255]
  10.times{owner.update};raise "collapse slope" unless owner.opacity==196
  owner.whiten
  raise "effect replacement" unless owner.blend_type==0 && owner.opacity==255 && owner.color.alpha==128
  3.times{owner.update};raise "whiten slope" unless owner.color.alpha==98
  owner.escape;26.times{owner.update}
  raise "escape duration vs visible" unless owner.opacity==0 && owner.effect?
  6.times{owner.update};raise "escape completion" if owner.effect?
  owner.blink_on;owner.update;first_alpha=owner.color.alpha;owner.blink_on;owner.update
  raise "blink phase" unless owner.blink? && !owner.effect? && first_alpha==90 && owner.color.alpha==84
  owner.blink_off;raise "blink end" if owner.blink? || owner.color.alpha!=0
  owner.y=60;owner.oy=20;owner.damage(-2,true)
  pop=Graphics.sprites.last
  12.times{owner.update};raise "popup bounce" unless pop.y==66 && pop.oy==20
  20.times{owner.update};raise "popup fade" unless pop.opacity==128 && owner.effect?
  8.times{owner.update};raise "popup release" unless pop.disposed? && !owner.effect?
  view=Viewport.new(0,0,260,360)
  a=RPG::Sprite.new(view);a.bitmap=Bitmap.new(32,40)
  anim=RPG::Animation.new
  anim.frame_max=2;anim.position=3;anim.animation_name="";anim.animation_hue=0;anim.timings=[]
  anim.frames=Array.new(2){|n|
    f=RPG::Animation::Frame.new;f.cell_max=1;f.cell_data=Table.new(1,8)
    f.cell_data[0,0]=n;f.cell_data[0,3]=100;f.cell_data[0,6]=255;f
  }
  before=Graphics.sprites.size;a.animation(anim,true)
  cell=Graphics.sprites[before]
  raise "viewport screen animation" unless [cell.x,cell.y,cell.z,cell.src_rect.x]==[130,200,2000,0]
  owner.animation(anim,true);raise "duplicate screen cells" unless Graphics.sprites.size==before+16 && owner.effect?
  a.x=10;a.y=4;raise "cell follows owner" unless [cell.x,cell.y]==[140,204]
  hold=Graphics.frame_count;Graphics.frame_count=1;a.update
  raise "odd frame advanced" unless cell.src_rect.x==0
  Graphics.frame_count=2;a.update
  raise "even frame lost" unless cell.src_rect.x==192
  a.update;raise "disposal" unless cell.disposed? && !a.effect?
  anim.position=0;a.loop_animation(anim)
  l=Graphics.sprites[-16];raise "top quarter" unless [l.x,l.y,l.z]==[26,14,2000]
  a.update;raise "loop repeats first frame" unless l.src_rect.x==0 && !a.effect?
  a.update;raise "loop advances" unless l.src_rect.x==192
  a.dispose_loop_animation;raise "loop release" unless l.disposed?
  Graphics.frame_count=hold;a.bitmap.dispose;a.dispose;view.dispose;owner.dispose
end

hue=Bitmap.new(3,1)
hue.set_pixel(0,0,Color.new(240,60,30,73))
hue.set_pixel(1,0,Color.new(120,120,120,0))
hue.set_pixel(2,0,Color.new(255,0,0,255))
hue.hue_change(-240)
raise "hue rotation" unless hue.get_pixel(0,0).to_a==[30,240,60,73] && hue.get_pixel(1,0).to_a==[120,120,120,0]
hue.hue_change(30)
raise "hue rounding" unless hue.get_pixel(2,0).to_a==[0,255,128,255]
hue.dispose

table=Table.new(2,3,2)
2.times{|z|3.times{|y|2.times{|x|table[x,y,z]=100*z+10*y+x}}}
copy=table.dup
table.resize(4,2,3)
raise "table clipped/initialized volumes" unless [table[1,1,1],table[2,0,0],table[0,0,2]]==[111,0,0]
table[1,1,1]=-4
raise "table independent copy" unless copy[1,1,1]==111
table.resize(2)
raise "table change rank" unless [table.xsize,table.ysize,table.zsize,table[1]]==[2,1,1,1]
raise "native resized table" unless Marshal.load(Marshal.dump(table))[1]==1
begin
  table.resize(10000000)
  raise "accepted invalid resize"
rescue RangeError
  raise "resize modified live table" unless table[1]==1
end

if $rgss_version==3
  window=Window.new(0,0,80,80)
  skin=Bitmap.new(128,128);skin.fill_rect(0,0,64,64,Color.new(80,90,100))
  skin.fill_rect(64,0,64,64,Color.new(200,150,60))
  window.windowskin=skin;window.back_opacity=255;window.tone=Tone.new(50,-30,10)
  frame=Graphics.snap_to_bitmap
  raise "tone applies to back only" unless frame.get_pixel(40,40)==Color.new(130,60,110) && frame.get_pixel(1,1)==Color.new(200,150,60)
  frame.dispose;window.tone.red=0;frame=Graphics.snap_to_bitmap
  raise "live window tone" unless frame.get_pixel(40,40).red==80
  frame.dispose;window.dispose;skin.dispose
end
if $rgss_version >= 2
  v=Viewport.new(0,0,20,20);sprite=Sprite.new(v);sprite.bitmap=Bitmap.new(20,20)
  sprite.bitmap.fill_rect(sprite.bitmap.rect,Color.new(45,200,80))
  v.flash(nil,2)
  frame=Graphics.snap_to_bitmap;raise "nil viewport flash" unless frame.get_pixel(10,10)==Color.new(0,0,0);frame.dispose
  2.times{v.update}
  frame=Graphics.snap_to_bitmap;raise "viewport restores" unless frame.get_pixel(10,10)==Color.new(45,200,80);frame.dispose
  v.color=Color.new(55,30,107);v.tone=Tone.new(80,80,80)
  frame=Graphics.snap_to_bitmap
  raise "immediate viewport color independent of tone" unless frame.get_pixel(10,10)==Color.new(55,30,107)
  frame.dispose
  v.color.blue=207
  frame=Graphics.snap_to_bitmap
  raise "live viewport color" unless frame.get_pixel(10,10)==Color.new(55,30,207)
  frame.dispose
  v.flash(Color.new(220,55,25),2)
  frame=Graphics.snap_to_bitmap
  raise "immediate viewport flash" unless frame.get_pixel(10,10)==Color.new(220,55,25)
  frame.dispose;2.times{v.update}
  frame=Graphics.snap_to_bitmap
  raise "viewport color after flash" unless frame.get_pixel(10,10)==Color.new(55,30,207)
  frame.dispose
  sprite.bitmap.dispose;sprite.dispose;v.dispose
end

font_probe=Bitmap.new(160,56)
face=font_probe.font
raise "nonexistent font" if Font.exist?("___missing_rgss_fixture___")
if Font.exist?("Arial")
  face.name=["___missing_rgss_fixture___","Arial"];fw=font_probe.text_size("Night 12:34").width
  face.name="Arial";raise "ordered face fallback" unless fw==font_probe.text_size("Night 12:34").width
end
if $rgss_version==3
  face.color=Color.new(255,255,255);face.out_color=Color.new(255,0,0,255)
  face.outline=true;face.shadow=false
  font_probe.draw_text(0,0,55,36,"MMM")
  pixels=(0...36).map{|y|(0...50).map{|x|font_probe.get_pixel(x,y)}}.flatten
  raise "drawn glyph outline" unless pixels.any?{|c|c.red>200 && c.green<50 && c.alpha>64}
  face.outline=false;font_probe.clear;font_probe.draw_text(0,0,55,36,"MMM")
  pixels=(0...36).map{|y|(0...50).map{|x|font_probe.get_pixel(x,y)}}.flatten
  raise "disabled outline" if pixels.any?{|c|c.red>200 && c.green<50 && c.alpha>64}
end
font_probe.dispose
if $rgss_version>=2
  view=Viewport.new(4,0,40,40)
  wave=Sprite.new(view);wave.x=8
  raise "wave defaults" unless [wave.wave_amp,wave.wave_length,wave.wave_speed,wave.wave_phase]==[0,180,360,0.0]
  wave.bitmap=Bitmap.new(8,32)
  ink=Color.new(170,201,77)
  wave.bitmap.fill_rect(wave.bitmap.rect,ink)
  wave.wave_amp=4;wave.wave_length=32
  snapshot=Graphics.snap_to_bitmap
  [12,16,12,8].each_with_index do |left,i|
    y=4+i*8
    raise "post-transform wave band #{i}" unless snapshot.get_pixel(left,y)==ink && snapshot.get_pixel(left-1,y)!=ink && snapshot.get_pixel(left+7,y)==ink
  end
  snapshot.dispose
  wave.wave_phase=358;wave.update
  raise "phase wraps on sprite update" unless wave.wave_phase==0
  wave.wave_speed=-180;wave.update
  raise "reverse phase" unless wave.wave_phase==359
  wave.wave_amp=-2
  snapshot=Graphics.snap_to_bitmap
  raise "wave contracts about center" unless snapshot.get_pixel(14,4)==ink && snapshot.get_pixel(13,4)!=ink && snapshot.get_pixel(18,4)!=ink
  snapshot.dispose
  wave.x=8;wave.y=24;wave.angle=90;wave.wave_amp=0
  before=Graphics.snap_to_bitmap
  wave.wave_phase=90;wave.wave_amp=4
  after=Graphics.snap_to_bitmap
  plain=(4...44).select{|x|before.get_pixel(x,20)==ink}
  bent=(4...44).select{|x|after.get_pixel(x,20)==ink}
  raise "horizontal wave after rotation" unless plain.size>0 && bent==plain.map{|x|x+4}.select{|x|x<44}
  before.dispose;after.dispose
  wave.bitmap.dispose;wave.dispose;view.dispose
end
