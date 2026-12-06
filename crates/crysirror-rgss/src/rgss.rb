# SPDX-License-Identifier: MPL-2.0
# Engine-facing properties are kept on the Ruby instances. Graphics.update
# publishes the visible sprite list, then waits for the next host frame.
module RGSSHost
  def self.rect_args(args)
    args[0].is_a?(Rect) ? args.shift.to_a : args.shift(4)
  end
end

if $rgss_version < 3
  class String
    alias rgss_character_slice []
    def [](*args)
      if args.size == 1 && args[0].is_a?(Integer)
        getbyte(args[0])
      elsif args[0].is_a?(Integer) || args[0].is_a?(Range)
        byteslice(*args)
      else
        rgss_character_slice(*args)
      end
    end
    alias rgss_string_append <<
    def <<(other)
      if other.is_a?(Integer)
        raise TypeError,"cannot append non-byte integer" unless (0..255).include?(other)
        return rgss_string_append([other].pack("C"))
      end
      rgss_string_append(other)
    end
    alias concat <<
    alias length bytesize
    alias size bytesize
  end
else
  module Kernel
    def rgss_main
      begin
        yield
      rescue RGSSReset
        retry
      end
    end
  end
  class RGSSReset < Exception; end
  class Encoding
    attr_reader :name
    def initialize(name); @name = name; end
    def to_s; @name; end
    UTF_8 = new("UTF-8")
    ASCII_8BIT = new("ASCII-8BIT")
    BINARY = ASCII_8BIT
    US_ASCII = new("US-ASCII")
    def self.find(name)
      return name if name.is_a?(Encoding)
      case name.to_s.upcase
      when "UTF-8","UTF8"; UTF_8
      when "ASCII-8BIT","BINARY"; BINARY
      when "US-ASCII","ASCII"; US_ASCII
      else; raise ArgumentError,"unsupported RGSS encoding #{name}"
      end
    end
  end
  class String
    def encoding
      return Encoding::US_ASCII if RGSSHost.call(:us_ascii,self)
      RGSSHost.call(:binary, self) ? Encoding::BINARY : Encoding::UTF_8
    end
    def force_encoding(name)
      enc=Encoding.find(name)
      raise RuntimeError,"cannot modify frozen String" if frozen?
      RGSSHost.call(:us_ascii,self,enc==Encoding::US_ASCII)
      RGSSHost.call(:binary,self,enc!=Encoding::UTF_8)
      self
    end
    def valid_encoding?; RGSSHost.call(:valid,self,encoding.name);end
    def ascii_only?; RGSSHost.call(:ascii,self);end
  end
end

class Rect
  attr_accessor :x,:y,:width,:height
  def initialize(*args); set(*args); end
  def set(*args)
    args = args.first.to_a if args.size == 1
    args = [0,0,0,0] if args.empty?
    raise ArgumentError unless args.size == 4
    @x,@y,@width,@height = args.map(&:to_i)
    self
  end
  def empty; set(0,0,0,0); end
  def to_a; [@x,@y,@width,@height]; end
  def ==(v); v.is_a?(Rect) && to_a == v.to_a; end
  def _dump(depth); to_a.pack("l<4"); end
  def self._load(s); new(*s.unpack("l<4")); end
end

class Color
  attr_reader :red,:green,:blue,:alpha
  def initialize(*args); args.empty? ? set(0,0,0,0) : set(*args); end
  def red=(v); @red=v.to_f.clamp(0,255); end
  def green=(v); @green=v.to_f.clamp(0,255); end
  def blue=(v); @blue=v.to_f.clamp(0,255); end
  def alpha=(v); @alpha=v.to_f.clamp(0,255); end
  def set(r,g=nil,b=nil,a=255)
    r,g,b,a=r.to_a if r.is_a?(Color)
    self.red=r; self.green=g; self.blue=b; self.alpha=a; self
  end
  def to_a; [@red,@green,@blue,@alpha]; end
  def ==(v); v.is_a?(Color) && to_a == v.to_a; end
  def _dump(depth); to_a.pack("E4"); end
  def self._load(s); new(*s.unpack("E4")); end
end

class Font
  class << self
    attr_accessor :default_name,:default_size,:default_color,:default_bold,:default_italic,:default_shadow
  end
  def self.exist?(name); RGSSHost.call(:font_exists,name); end
  self.default_name = ["Arial", ["Verdana","Arial","Courier New"], "VL Gothic"][$rgss_version-1]
  self.default_size = [22,20,24][$rgss_version-1]
  if $rgss_version==3
    class << self
      attr_accessor :default_outline, :default_out_color
    end
    attr_accessor :outline,:out_color
    self.default_outline=true
    self.default_out_color=Color.new(0,0,0,128)
  end
  self.default_color = Color.new(255,255,255)
  self.default_italic=false
  self.default_shadow=$rgss_version==2
  self.default_bold=false
  attr_accessor :name,:size,:color,:bold,:italic,:shadow
  def initialize_copy(src)
    @color=src.color.dup
    @out_color=src.out_color.dup if $rgss_version==3
    @name=src.name.dup
  end
  def initialize(name=Font.default_name,size=Font.default_size)
    if $rgss_version==3
      @outline=Font.default_outline
      @out_color=Font.default_out_color.dup
    end
    @italic,@shadow=Font.default_italic,Font.default_shadow
    @name,@size,@color,@bold=name,size,Font.default_color.dup,Font.default_bold
  end
end

class Bitmap
  attr_reader :width,:height,:rgss_id
  attr_accessor :font
  def initialize(*args)
    if args.size==1
      @rgss_id,@width,@height=RGSSHost.call(:load_bitmap,args.first)
    else
      @width,@height=args
      @rgss_id=RGSSHost.call(:new_bitmap,@width,@height)
    end
    @rgss_guard=RGSSHost.call(:bitmap_guard,@rgss_id)
    @font=Font.new
  end
  def self.rgss_snapshot(data)
    image=allocate
    image.send(:initialize_snapshot,data)
    image
  end
  def initialize_snapshot(data)
    @rgss_id,@width,@height=data
    @rgss_guard=RGSSHost.call(:bitmap_guard,@rgss_id)
    @font=Font.new
  end
  private :initialize_snapshot
  def initialize_copy(src)
    @rgss_id=RGSSHost.call(:copy_bitmap,src.rgss_id)
    @rgss_guard=RGSSHost.call(:bitmap_guard,@rgss_id)
    @font=src.font.dup
  end
  def rect; Rect.new(0,0,@width,@height); end
  def disposed?; @rgss_id.nil?; end
  def dispose
    RGSSHost.call(:dispose,@rgss_id) unless disposed?
    @rgss_id=@rgss_guard=nil
  end
  def fill_rect(*args)
    r=RGSSHost.rect_args(args)
    RGSSHost.call(:fill,@rgss_id,*r,*args.first.to_a.map(&:to_i))
  end
  def clear_rect(*args); fill_rect(*args,Color.new(0,0,0,0)); end
  def clear; clear_rect(rect); end
  def set_pixel(x,y,color); fill_rect(x,y,1,1,color); end
  def hue_change(degrees); RGSSHost.call(:hue,@rgss_id,degrees); self; end
  def get_pixel(x,y); Color.new(*RGSSHost.call(:pixel,@rgss_id,x,y)); end
  def blt(x,y,src,r,opacity=255); RGSSHost.call(:blt,@rgss_id,x,y,src.rgss_id,*r.to_a,opacity); end
  def stretch_blt(dst,src,r,opacity=255); RGSSHost.call(:stretch,@rgss_id,*dst.to_a,src.rgss_id,*r.to_a,opacity); end
  def rgss_revision; RGSSHost.call(:revision,@rgss_id); end
  def draw_text(*args)
    r=RGSSHost.rect_args(args)
    outline=$rgss_version==3 && @font.outline ? @font.out_color.to_a.map(&:to_i) : []
    RGSSHost.call(:text,args[0].to_s,Array(@font.name),@font.size,@rgss_id,*r,args[1]||0,*@font.color.to_a.map(&:to_i),@font.bold ? 1 : 0,@font.italic ? 1 : 0,@font.shadow ? 1 : 0,*outline)
  end
  def text_size(text); Rect.new(0,0,*RGSSHost.call(:measure,text.to_s,Array(@font.name),@font.size,@font.bold ? 1 : 0,@font.italic ? 1 : 0)); end
end

module Graphics
  @width,@height = $rgss_version==1 ? [640,480] : [544,416]
  @frame_rate = $rgss_version==1 ? 40 : 60
  @frame_count=0
  @brightness=255
  @frozen=false
  @sprites=[]
  @managers=[]
  @next_id=0
  class << self
    attr_reader :width,:height,:sprites,:managers
    attr_accessor :frame_count
    attr_reader :frame_rate
    def frame_rate=(v); @frame_rate=v.to_i.clamp(10,120); end
    def register(s)
      @next_id+=1
      @sprites << s
      @next_id
    end
    def rgss_frame(op,old_alpha=0,rule_args=[])
      @managers.each(&:rgss_prepare)
      @sprites.each(&:rgss_draw)
      RGSSHost.call(op,@frame_rate,@width,@height,old_alpha,@brightness,*rule_args)
    end
    if $rgss_version>=2
      def snap_to_bitmap
        Bitmap.rgss_snapshot(rgss_frame(:snapshot))
      end
    end
    def freeze
      rgss_frame(:freeze)
      @frozen=true
      nil
    end
    def transition(duration=10,filename="",vague=40)
      return unless @frozen
      rule=Bitmap.new(filename) if duration.to_i>0 && filename && !filename.empty?
      RGSSHost.call(:invert_rule,rule.rgss_id) if rule
      @frozen=false;@brightness=255
      n=duration.to_i
      n.times do |frame|
        if rule
          rgss_frame(:frame,255,[rule.rgss_id,frame.to_f/n,vague.to_i.clamp(1,256)])
        else
          rgss_frame(:frame,255-(255*frame/n))
        end
        @frame_count+=1
      end
      nil
    ensure
      rule.dispose if rule
    end
    attr_reader :brightness
    def brightness=(v); @brightness=v.to_i.clamp(0,255);end
    def update
      return if @frozen
      rgss_frame(:frame)
      @frame_count+=1
      nil
    end
    def wait(n); n.times {update}; end
  end
end

class Viewport
  attr_accessor :rect,:ox,:oy,:z,:visible
  def initialize(*args)
    @rect=args.empty? ? Rect.new(0,0,Graphics.width,Graphics.height) : Rect.new(*args)
    @ox=@oy=@z=0; @visible=true; @disposed=false
  end
  def dispose; @disposed=true; end
  def disposed?; @disposed; end
end

class Sprite
  attr_accessor :x,:y,:z,:ox,:oy,:visible,:opacity,:viewport,:src_rect
  attr_reader :bitmap
  def opacity=(v); @opacity=v.to_i.clamp(0,255); end
  def width;@src_rect.width;end
  def height;@src_rect.height;end
  attr_accessor :zoom_x,:zoom_y,:angle,:mirror,:blend_type,:bush_depth,:bush_opacity
  attr_writer :tone,:color
  def tone; @tone ||= Tone.new; end
  def color; @color ||= Color.new; end
  def flash(ink,frames)
    @rgss_flash=ink && ink.dup;@rgss_flash_ticks=@rgss_flash_total=[frames.to_i,0].max
  end
  if $rgss_version>=2
    attr_reader :wave_amp,:wave_length,:wave_speed,:wave_phase
    def wave_amp=(v);@wave_amp=v.to_i;end
    def wave_length=(v);@wave_length=v.to_i;end
    def wave_speed=(v);@wave_speed=v.to_i;end
    def wave_phase=(v);@wave_phase=v.to_f % 360.0;end
  end
  def update
    @rgss_flash_ticks-=1 if @rgss_flash_ticks && @rgss_flash_ticks>0
    @wave_phase=(@wave_phase+@wave_speed/180.0)%360.0 if @wave_phase && @wave_speed!=0
    nil
  end
  def initialize(viewport=nil)
    @viewport=viewport; @x=@y=@ox=@oy=@z=0; @visible=true; @opacity=255; @src_rect=Rect.new
    @wave_amp,@wave_length,@wave_speed,@wave_phase=0,180,360,0.0 if $rgss_version>=2
    @zoom_x=@zoom_y=1.0;@angle=@blend_type=@bush_depth=0;@bush_opacity=128;@mirror=false
    @rgss_id=Graphics.register(self)
  end
  def bitmap=(v); @bitmap=v; @src_rect=v ? v.rect : Rect.new; end
  def disposed?; @rgss_id.nil?; end
  def dispose; Graphics.sprites.delete(self); @rgss_id=nil; @bitmap=nil; end
  def rgss_draw
    return unless @visible && @opacity>0 && @bitmap && !@bitmap.disposed? && !disposed?
    x=@x-@ox; y=@y-@oy
    if @viewport
      return if @viewport.disposed? || !@viewport.visible || @viewport.rgss_flash_hidden?
      clip=@viewport.rect.to_a
      x+=clip[0]-@viewport.ox; y+=clip[1]-@viewport.oy
      order=[@viewport.z,@z]
    else
      clip=[0,0,Graphics.width,Graphics.height]; order=[@z,0]
    end
    t=@tone
    vt=@viewport && !@viewport.rgss_overlay?(self) && @viewport.rgss_tone
    t=vt if vt && (!t || t.to_a==[0,0,0,0])
    c=@color
    if @rgss_flash_ticks && @rgss_flash_ticks>0
      return unless @rgss_flash
      c=@rgss_flash.dup;c.alpha=c.alpha*@rgss_flash_ticks/@rgss_flash_total
    end
    wave=@wave_amp && @wave_amp!=0
    if !wave && !t && !c && @blend_type==0 && @zoom_x==1 && @zoom_y==1 && @angle==0 && !@mirror && @bush_depth==0
      RGSSHost.call(:draw,@rgss_id,@bitmap.rgss_id,x,y,*@src_rect.to_a,*clip,*order,@opacity)
      return
    end
    tone=t ? t.to_a : [0,0,0,0]; color=c ? c.to_a : [0,0,0,0]
    sx,sy,w,h=@src_rect.to_a
    bush=@bush_depth.to_i.clamp(0,h)
    style=[@zoom_x,@zoom_y,@angle,@mirror ? 1 : 0,@blend_type,*tone,*color]
    style += [@wave_amp,@wave_length,@wave_phase,Graphics.height,h,0] if wave
    RGSSHost.call(:draw,@rgss_id,@bitmap.rgss_id,x,y,sx,sy,w,h-bush,*clip,*order,@opacity,@ox,@oy,*style) if h>bush
    style[-1]=h-bush if wave && bush>0
    RGSSHost.call(:draw,@rgss_id|0x40000000,@bitmap.rgss_id,x,y+h-bush,sx,sy+h-bush,w,bush,*clip,*order,@opacity*@bush_opacity/255,@ox,@oy-h+bush,*style) if bush>0
  end
end

module Input
  CODES={:DOWN=>2,:LEFT=>4,:RIGHT=>6,:UP=>8,:A=>11,:B=>12,:C=>13,:X=>14,:Y=>15,:Z=>16,:L=>17,:R=>18,:SHIFT=>21,:CTRL=>22,:ALT=>23,:F5=>25,:F6=>26,:F7=>27,:F8=>28,:F9=>29}
  CODES.each{|k,v| const_set(k,v)}
  @down=@trigger=@repeat=0
  @repeating=nil
  @age=0
  class << self
    def update
      down,pulse=RGSSHost.call(:input)
      @trigger=(down & ~@down)|pulse; @down=down
      rgss_directions
      key=CODES.values.find{|v| (@trigger & (1<<v))!=0}
      @repeat=0
      if key
        @repeating=key; @age=0; @repeat=1<<key
      elsif @repeating && (@down & (1<<@repeating))!=0
        @age+=1
        delay,step=$rgss_version==1 ? [15,4] : [23,6]
        @repeat=1<<@repeating if @age>=delay && ((@age+1)%step)==0
      else
        @repeating=nil
      end
      nil
    end
    def bit(key); 1<<(key.is_a?(Symbol) ? CODES.fetch(key) : key); end
    def press?(key); (@down & bit(key))!=0; end
    def trigger?(key); (@trigger & bit(key))!=0; end
    def repeat?(key); (@repeat & bit(key))!=0; end
    def dir4; @dir4 || 0; end
    def dir8; @dir8 || 0; end
    def rgss_directions
      held=[2,4,6,8].select{|d|press?(d)}
      primary=held.first
      cross=case primary;when 2,8;[4,6];when 4,6;[2,8];else;[];end
      other=cross.find{|d|held.include?(d)}
      @dir8=other ? ((primary==2 || other==2 ? 2 : 8)+(primary==4 || other==4 ? -1 : 1)) : (held.size==1 ? primary : 0)
      if held==[2,8] || held==[4,6]
        @dir4=0
      elsif @previous && held.include?(@previous)
        preference=[2,8].include?(@previous) ? [4,6,10-@previous] : [2,8,10-@previous]
        @dir4=preference.find{|d|held.include?(d)} || @previous
      else
        @previous=primary;@dir4=primary || 0
      end
    end
  end
end
module Audio
  class << self
    if $rgss_version==3
      def bgm_play(name,vol=100,pitch=100,pos=0);RGSSHost.call(:audio,0,name,vol,pitch,pos);end
      def bgs_play(name,vol=100,pitch=100,pos=0);RGSSHost.call(:audio,1,name,vol,pitch,pos);end
      def bgm_pos;RGSSHost.call(:audio_position,0);end
      def bgs_pos;RGSSHost.call(:audio_position,1);end
    else
      def bgm_play(name,vol=100,pitch=100);RGSSHost.call(:audio,0,name,vol,pitch,0);end
      def bgs_play(name,vol=100,pitch=100);RGSSHost.call(:audio,1,name,vol,pitch,0);end
    end
    def se_play(name,vol=100,pitch=100);RGSSHost.call(:audio,3,name,vol,pitch,0);end
    def se_stop; RGSSHost.call(:stop,3,0);end
    def bgm_stop; RGSSHost.call(:stop,0,0); end
    def bgs_stop; RGSSHost.call(:stop,1,0); end
    def bgm_fade(ms); RGSSHost.call(:stop,0,ms); end
    def bgs_fade(ms); RGSSHost.call(:stop,1,ms); end
  end
end
