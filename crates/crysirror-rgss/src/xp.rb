# SPDX-License-Identifier: MPL-2.0
if $rgss_version==1
  module RPG::Cache
    @images={}
    class << self
      def load_bitmap(folder,name,hue=0)
        key=[folder,name,hue]; image=@images[key]
        return image if image && !image.disposed?
        image=name.empty? ? Bitmap.new(32,32) : Bitmap.new(folder+name)
        image.hue_change(hue) if hue%360!=0
        @images[key]=image
      end
      def tile(name,id,hue=0)
        key=[:tile,name,id,hue]; image=@images[key]
        return image if image && !image.disposed?
        src=tileset(name); image=Bitmap.new(32,32)
        n=id-384;image.blt(0,0,src,Rect.new(n%8*32,n/8*32,32,32))
        image.hue_change(hue) if hue%360!=0
        @images[key]=image
      end
      def clear;@images.clear;end
    end
    {"animation"=>"Animations","autotile"=>"Autotiles","battleback"=>"Battlebacks","battler"=>"Battlers","character"=>"Characters","fog"=>"Fogs","gameover"=>"Gameovers","icon"=>"Icons","panorama"=>"Panoramas","picture"=>"Pictures","tileset"=>"Tilesets","title"=>"Titles","transition"=>"Transitions","windowskin"=>"Windowskins"}.each do |method,folder|
      define_singleton_method(method){|name,hue=0|load_bitmap("Graphics/"+folder+"/",name,hue)}
    end
  end
  class RPG::Sprite < ::Sprite
    def initialize(viewport=nil)
      super(viewport)
      @effect_duration=0;@effect_type=nil;@blink=false;@blink_phase=0
    end
    def begin_effect(type, duration, opacity, blend, tint)
      @effect_type, @effect_duration = type, duration
      self.opacity = opacity
      self.blend_type = blend
      color.set(*tint)
    end
    private :begin_effect

    def appear; begin_effect(:appear, 16, 0, 0, [0,0,0,0]); end
    def escape; begin_effect(:escape, 32, 255, 0, [0,0,0,0]); end
    def collapse; begin_effect(:collapse, 48, 255, 1, [255,64,64,255]); end
    def whiten; begin_effect(:whiten, 16, 255, 0, [255,255,255,128]); end
    def blink?; @blink; end
    def blink_on
      @blink_phase=0 unless @blink
      @blink=true
    end
    def blink_off
      color.set(0,0,0,0) if @blink
      @blink=false
    end
    def effect?;@effect_duration>0 || !!@animation || !!@damage_sprite;end
    def update
      super
      if @effect_duration>0
        @effect_duration-=1
        case @effect_type
        when :whiten;color.alpha=128-(16-@effect_duration)*10
        when :appear;self.opacity=[(16-@effect_duration)*16,255].min
        when :escape;self.opacity=256-(32-@effect_duration)*10
        when :collapse;self.opacity=256-(48-@effect_duration)*6
        end
      end
      if @blink
        @blink_phase=(@blink_phase+1)%32
        color.set(255,255,255,(@blink_phase-16).abs*6)
      end
      if Graphics.frame_count.even?
        if @animation
          @animation[:index]+=1
          if @animation[:index] >= @animation[:data].frame_max
            dispose_animation
          else
            show_cells(@animation)
          end
        end
        if @loop_animation
          show_cells(@loop_animation)
          @loop_animation[:index]=(@loop_animation[:index]+1) % @loop_animation[:data].frame_max
        end
      end
      @@screen_animations.clear
      if @damage_sprite
        @damage_ticks-=1
        case @damage_ticks
        when 38..39; @damage_sprite.y-=4
        when 36..37; @damage_sprite.y-=2
        when 34..35; @damage_sprite.y+=2
        when 28..33; @damage_sprite.y+=4
        end
        @damage_sprite.opacity=256-(12-@damage_ticks)*32
        clear_damage if @damage_ticks<=0
      end
    end
    def damage(value,critical)
      clear_damage
      @damage_sprite=::Sprite.new(viewport)
      image=Bitmap.new(160,48);@damage_sprite.bitmap=image
      image.font.name="Arial Black";image.font.size=32
      image.font.color=Color.new(0,0,0)
      text=value.is_a?(Numeric) ? value.abs.to_s : value.to_s
      [[-1,-1],[1,-1],[-1,1],[1,1]].each{|dx,dy|image.draw_text(dx,12+dy,160,36,text,1)}
      image.font.color=value.is_a?(Numeric) && value<0 ? Color.new(176,255,144) : Color.new(255,255,255)
      image.draw_text(0,12,160,36,text,1)
      if critical
        image.font.size=20
        image.font.color.set(0,0,0)
        [-1,1].each{|dx|[-1,1].each{|dy|image.draw_text(dx,dy,160,20,"CRITICAL",1)}}
        image.font.color.set(255,255,255)
        image.draw_text(0,0,160,20,"CRITICAL",1)
      end
      @damage_sprite.x=x;@damage_sprite.y=y-oy/2;@damage_sprite.ox=80;@damage_sprite.oy=20
      @damage_sprite.z=3000;@damage_ticks=40
    end
    def clear_damage
      if @damage_sprite;@damage_sprite.bitmap.dispose;@damage_sprite.dispose;@damage_sprite=nil;end
    end
    alias dispose_damage clear_damage
    @@screen_animations=[]
    @@sheet_users={}
    def cell_track(data,hit,looping)
      return unless data && data.frame_max>0
      cells=[]
      sheet=nil
      if looping || data.position!=3 || !@@screen_animations.include?(data)
        sheet=RPG::Cache.animation(data.animation_name,data.animation_hue)
        @@sheet_users[sheet]=@@sheet_users.fetch(sheet,0)+1
        cells=Array.new(16){::Sprite.new(viewport)}
        cells.each{|s|s.bitmap=sheet;s.visible=false}
        @@screen_animations << data unless looping || @@screen_animations.include?(data)
      end
      {data:data, hit:hit, index:0, cells:cells, sheet:sheet}
    end
    def animation(data,hit)
      dispose_animation
      @animation=cell_track(data,hit,false)
      show_cells(@animation) if @animation
    end
    def loop_animation(data)
      return if @loop_animation && @loop_animation[:data].equal?(data)
      dispose_loop_animation
      @loop_animation=cell_track(data,true,true)
      show_cells(@loop_animation) if @loop_animation
    end
    def show_cells(track)
        data=track[:data]
        frame=data.frames[track[:index]]
        track[:cells].each_with_index do |s,i|
          pattern=i<frame.cell_max ? frame.cell_data[i,0] : -1
          s.visible=pattern && pattern>=0;next unless s.visible
          s.src_rect.set(pattern%5*192,pattern/5*192,192,192)
          position=data.position
          if position==3
            cx=viewport ? viewport.rect.width/2 : 320
            cy=viewport ? viewport.rect.height-160 : 240
          else
            cx=x-ox+src_rect.width/2
            cy=y-oy+src_rect.height/2
            cy-=src_rect.height/4 if position==0
            cy+=src_rect.height/4 if position==2
          end
          s.x=cx+frame.cell_data[i,1];s.y=cy+frame.cell_data[i,2];s.ox=s.oy=96;s.z=2000
          s.zoom_x=s.zoom_y=frame.cell_data[i,3]/100.0;s.angle=frame.cell_data[i,4];s.mirror=frame.cell_data[i,5]==1
          s.opacity=frame.cell_data[i,6]*opacity/255;s.blend_type=frame.cell_data[i,7]
        end
        data.timings.each do |t|
          next unless t.frame==track[:index] && (t.condition==0 || (t.condition==1 && track[:hit]) || (t.condition==2 && !track[:hit]))
          Audio.se_play("Audio/SE/"+t.se.name,t.se.volume,t.se.pitch) unless t.se.name.empty?
          target=t.flash_scope==2 ? viewport : self
          target.flash(t.flash_scope==3 ? nil : t.flash_color,t.flash_duration*2) if target && t.flash_scope!=0
        end
    end
    def clear_cells(track)
      return unless track
      track[:cells].each(&:dispose)
      sheet=track[:sheet]
      if sheet
        @@sheet_users[sheet]-=1
        if @@sheet_users[sheet]==0
          @@sheet_users.delete(sheet)
          sheet.dispose
        end
      end
    end
    def dispose_animation; clear_cells(@animation); @animation=nil; end
    def dispose_loop_animation; clear_cells(@loop_animation); @loop_animation=nil; end
    def x=(value)
      delta=value-x
      [@animation,@loop_animation].compact.each{|t|t[:cells].each{|s|s.x+=delta}} unless delta==0
      super
    end
    def y=(value)
      delta=value-y
      [@animation,@loop_animation].compact.each{|t|t[:cells].each{|s|s.y+=delta}} unless delta==0
      super
    end
    def dispose
      dispose_animation;dispose_loop_animation;dispose_damage;super
    end
  end
end

if $rgss_version==1
  class RPG::Weather
    attr_accessor :type,:max,:ox,:oy
    def initialize(viewport)
      @viewport=viewport;@type=@max=@ox=@oy=0
      @drops=[];@images={}
    end
    def particle_image
      @images[@type] ||= begin
        w,h=[[0,0],[7,56],[34,64],[6,6]][@type]
        image=Bitmap.new(w,h); ink=Color.new(255,255,255,220)
        if @type==3
          image.fill_rect(1,0,4,6,ink);image.fill_rect(0,1,6,4,ink)
        else
          h.times{|y|image.fill_rect(w-1-y*w/h,y,@type==1 ? 1 : 2,1,ink)}
        end
        image
      end
    end
    def update
      n=(1..3).include?(@type) ? @max.to_i.clamp(0,40) : 0
      @drops.pop.dispose while @drops.size>n
      return if n==0
      while @drops.size<n
        s=::Sprite.new(@viewport);s.z=1000;s.opacity=0;@drops << s
      end
      dx,dy,fade=[[0,0,0],[-2,16,8],[-8,16,12],[-2,8,8]][@type]
      image=particle_image
      @drops.each do |s|
        s.bitmap=image unless s.bitmap.equal?(image)
        s.ox=@ox;s.oy=@oy;s.x+=dx;s.y+=dy;s.opacity-=fade
        if s.opacity<64 || s.x-@ox < -50 || s.y-@oy>Graphics.height+50
          s.x=rand(Graphics.width+160)-50+@ox;s.y=rand(Graphics.height+160)-200+@oy;s.opacity=255
        end
      end
    end
    def dispose;@drops.each(&:dispose);@images.each_value(&:dispose);end
  end
end
