# SPDX-License-Identifier: MPL-2.0
# Sprite and Plane tone/color under a toned Viewport, checked against the stages
# applied one after another (sprite tone, sprite color, viewport tone).
W=[0.299,0.587,0.114]
def tone_stage(p,t)
  l=p[0]*W[0]+p[1]*W[1]+p[2]*W[2]; g=t[3]/255.0
  (0..2).map{|k| p[k]*(1-g)+l*g+t[k]}
end
def color_stage(p,c)
  a=c[3]/255.0
  (0..2).map{|k| p[k]*(1-a)+c[k]*a}
end
base=[100,150,200]
cases=[
  [[20,-30,40,128],[0,0,0,0],[-10,10,0,255]],
  [[0,0,0,0],[255,0,0,64],[30,0,-20,100]],
  [[20,-30,40,128],[0,0,255,90],[-10,10,30,60]],
  [[0,0,0,0],[0,0,0,0],[15,-25,5,200]],
]
bm=Bitmap.new(32,32); bm.fill_rect(0,0,32,32,Color.new(*base))
keep=[]
cases.each_with_index do |(t,c,v),i|
  [false,true].each do |plane|
    vp=Viewport.new(i*40,plane ? 60 : 0,32,32); vp.tone=Tone.new(*v); vp.z=10
    s=plane ? Plane.new(vp) : Sprite.new(vp)
    s.bitmap=bm; s.tone=Tone.new(*t); s.color=Color.new(*c)
    keep << [vp,s]
  end
end
Graphics.update
snap=Graphics.snap_to_bitmap
bad=[]
cases.each_with_index do |(t,c,v),i|
  want=tone_stage(color_stage(tone_stage(base,t),c),v).map{|x| x.round.clamp(0,255)}
  [0,60].each do |y|
    px=snap.get_pixel(i*40+8,y+8); got=[px.red,px.green,px.blue].map(&:to_i)
    bad << "case #{i} #{y==0 ? 'sprite' : 'plane'}: #{got.inspect} expected #{want.inspect}" if got.zip(want).any?{|a,b| (a-b).abs>1}
  end
end
File.open("win32-result.txt","wb"){|f| f.write(bad.empty? ? "passed" : bad.join("\n"))}
loop { Graphics.update }
