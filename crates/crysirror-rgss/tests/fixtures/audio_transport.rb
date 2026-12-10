# SPDX-License-Identifier: MPL-2.0
# The older editions do not expose a script clock. Observe their mixer cursor
# through the same read-only bridge used by the Ace API, independently of play.
ace=$rgss_version==3
raise "position API edition" unless Audio.respond_to?(:bgm_pos)==ace && Audio.respond_to?(:bgs_pos)==ace
bgm=lambda{ace ? Audio.bgm_pos : RGSSHost.call(:audio_position,0)}
bgs=lambda{ace ? Audio.bgs_pos : RGSSHost.call(:audio_position,1)}
wait=lambda{|n|n.times{Graphics.update}}
raise "initial position" unless bgm.call==0 && bgs.call==0
if ace
  Audio.bgm_play("Audio/Clock",60,100,1100)
  Audio.bgs_play("Audio/Clock",40,100,2200)
  raise "separate start positions" unless (1100..1700).include?(bgm.call) && (2200..2800).include?(bgs.call)
else
  Audio.bgm_play("Audio/Clock",60)
  Audio.bgs_play("Audio/Clock",40)
end
Audio.me_play("Audio/Effect",70)
wait.call(Graphics.frame_rate/2)
first=bgm.call; ambience=bgs.call
wait.call(Graphics.frame_rate/4)
second=bgm.call
raise "ME did not park only the music #{first} #{second}" unless first>0 && first==second && bgs.call>ambience
# Wait on measured mixer progress. Headless presentation and mixer blocks
# need not advance an equal number of milliseconds per Ruby update.
limit=18
while bgm.call==second && limit>0
  wait.call(10)
  limit-=1
end
resumed=bgm.call
raise "natural ME completion lost BGM cursor #{first} -> #{resumed}, ambient #{ambience} -> #{bgs.call}" unless resumed>second
Audio.me_play("Audio/Effect")
Audio.bgm_play("Audio/Clock",75)
wait.call(Graphics.frame_rate/4)
replacement=bgm.call
wait.call(4)
raise "BGM replacement advanced under ME" unless replacement==bgm.call
Audio.me_stop
wait.call(Graphics.frame_rate/4)
raise "ME stop left replacement paused" unless bgm.call>replacement
Audio.me_play("Audio/Effect")
Audio.bgm_stop
Audio.me_stop
wait.call(4)
raise "stopped BGM resurrected" unless bgm.call==0
Audio.bgs_fade(160)
wait.call(Graphics.frame_rate/2)
raise "BGS fade did not finish" unless bgs.call==0
File.open("Positions.dat","wb"){|f|f.write([first,second,resumed,replacement].join(","))}
loop{Graphics.update}
