# SPDX-License-Identifier: MPL-2.0
class Window
  attr_accessor :viewport,:windowskin,:contents,:x,:y,:width,:height,:z,:ox,:oy,:opacity,:back_opacity,:contents_opacity,:visible,:active,:padding,:padding_bottom
  attr_reader :cursor_rect,:openness,:tone
  def initialize(x=0,y=0,width=0,height=0)
    @x,@y,@width,@height=x,y,width,height
    @z=$rgss_version==1 ? 0 : 100
    @padding=$rgss_version==3 ? 12 : 16
    @padding_bottom=@padding
    @ox=@oy=0; @opacity=@contents_opacity=@openness=255
    @back_opacity=$rgss_version==3 ? 192 : 255
    @tone=Tone.new
    @contents=Bitmap.new([width-2*@padding,1].max,[height-2*@padding,1].max) if $rgss_version>=2
    @stretch=true
    @arrows_visible=true;@rgss_arrows=[]
    @visible=@active=true;@cursor_rect=Rect.new;@rgss_age=0
    @rgss_background=Sprite.new;@rgss_cursor=Sprite.new;@rgss_ink=Sprite.new;@rgss_pause_arrow=Sprite.new
    Graphics.managers << self
  end
  def dispose
    return if disposed?
    Graphics.managers.delete(self)
    @rgss_arrows.compact.each(&:dispose)
    [@rgss_background,@rgss_cursor,@rgss_ink,@rgss_pause_arrow].each(&:dispose)
    @rgss_frame_bitmap.dispose if @rgss_frame_bitmap
    @rgss_cursor_bitmap.dispose if @rgss_cursor_bitmap
    @disposed=true
  end
  def disposed?; !!@disposed; end
  def opacity=(v);@opacity=v.to_i.clamp(0,255);end
  def contents_opacity=(v);@contents_opacity=v.to_i.clamp(0,255);end
  def back_opacity=(v);@back_opacity=v.to_i.clamp(0,255);end
  attr_accessor :arrows_visible if $rgss_version==3
  attr_accessor :stretch if $rgss_version==1
  attr_accessor :pause
  def tone=(value); @tone.set(value); end if $rgss_version==3
  def cursor_rect=(rect); @cursor_rect.set(rect); end
  def openness=(v); @openness=v.to_i.clamp(0,255); end
  def open?; @openness==255; end
  def close?; @openness==0; end
  def update; @rgss_age=(@rgss_age+1)%32; end
  def move(x,y,w,h); @x,@y,@width,@height=x,y,w,h; end
  def rgss_skin_border(dest,x,y,span,edge)
    # Stretch the edge strips independently so corner pixels keep their size.
    w=dest.width;h=dest.height;e=[edge,w/2,h/2].min
    dx=[0,e,w-e,w];dy=[0,e,h-e,h]
    src=[0,edge,span-edge,span]
    3.times do |i|
      3.times do |j|
        next if i==1 && j==1 && span==64
        dw=dx[i+1]-dx[i];dh=dy[j+1]-dy[j];next if dw<=0 || dh<=0
        dest.stretch_blt(Rect.new(dx[i],dy[j],dw,dh),@windowskin,Rect.new(x+src[i],y+src[j],src[i+1]-src[i],src[j+1]-src[j]))
      end
    end
  end
  def rgss_prepare
    visible=@visible && @openness>0 && @width>0 && @height>0
    [@rgss_background,@rgss_cursor,@rgss_ink,@rgss_pause_arrow].each{|s|s.viewport=@viewport;s.visible=visible;s.z=@z}
    @rgss_arrows.each{|s|s.visible=false if s}
    return unless visible
    has_skin=@windowskin && !@windowskin.disposed?
    @rgss_background.visible=!!has_skin && @opacity>0
    if @rgss_background.visible
      key=[@windowskin.rgss_id,@windowskin.rgss_revision,@width,@height,@back_opacity,@stretch,@tone.to_a]
      if key!=@rgss_frame_key
        @rgss_frame_bitmap.dispose if @rgss_frame_bitmap
        @rgss_frame_bitmap=Bitmap.new(@width,@height)
        src_size=$rgss_version==1 ? 128 : 64
        inside=Rect.new(2,2,[@width-4,0].max,[@height-4,0].max)
        if $rgss_version!=1 || @stretch
          @rgss_frame_bitmap.stretch_blt(inside,@windowskin,Rect.new(0,0,src_size,src_size),@back_opacity)
        end
        if $rgss_version!=1 || !@stretch
          tile_y=$rgss_version==1 ? 0 : 64
          y=0
          while y<inside.height
            x=0
            while x<inside.width
              part=Rect.new(0,tile_y,[src_size,inside.width-x].min,[src_size,inside.height-y].min)
              @rgss_frame_bitmap.blt(2+x,2+y,@windowskin,part,@back_opacity)
              x+=src_size
            end
            y+=src_size
          end
        end
        if $rgss_version==3 && @tone.to_a.any?{|n|n!=0}
          RGSSHost.call(:window_tone,@rgss_frame_bitmap.rgss_id,*@tone.to_a)
        end
        rgss_skin_border(@rgss_frame_bitmap,src_size,0,64,16)
        @rgss_background.bitmap=@rgss_frame_bitmap;@rgss_frame_key=key
      end
      shown=@height*@openness/255; top=(@height-shown)/2
      @rgss_background.x=@x;@rgss_background.y=@y+top
      @rgss_background.src_rect.set(0,top,@width,shown);@rgss_background.opacity=@opacity
    end
    iw=[0,@width-2*@padding].max;ih=[0,@height-@padding-@padding_bottom].max
    @rgss_ink.visible=!!(@openness==255 && @contents && !@contents.disposed?)
    if @rgss_ink.visible
      @rgss_ink.bitmap=@contents unless @rgss_ink.bitmap.equal?(@contents)
      @rgss_ink.x=@x+@padding;@rgss_ink.y=@y+@padding
      @rgss_ink.src_rect.set(@ox,@oy,iw,ih);@rgss_ink.opacity=@contents_opacity
    end
    if has_skin && @arrows_visible && @openness==255 && @contents && !@contents.disposed?
      off=$rgss_version==1 ? 128 : 64
      # Four scroll indicators in the windowskin frame's central 32-pixel cell.
      states=[@ox>0,@oy>0,@ox+iw<@contents.width,@oy+ih<@contents.height]
      states.each_with_index do |show,i|
        next unless show
        s=@rgss_arrows[i] ||= Sprite.new
        sx,sy,w,h,dx,dy=[[16,24,8,16,4,@height/2-8],[24,16,16,8,@width/2-8,4],
          [40,24,8,16,@width-12,@height/2-8],[24,40,16,8,@width/2-8,@height-12]][i]
        s.bitmap=@windowskin unless s.bitmap.equal?(@windowskin);s.src_rect.set(off+sx,sy,w,h)
        s.x=@x+dx;s.y=@y+dy;s.z=@z;s.opacity=@opacity;s.viewport=@viewport;s.visible=true
      end
    end
    @rgss_pause_arrow.visible=!!(@pause && has_skin && @openness==255)
    if @rgss_pause_arrow.visible
      @rgss_pause_arrow.bitmap=@windowskin unless @rgss_pause_arrow.bitmap.equal?(@windowskin)
      px,py=$rgss_version==1 ? [160,64] : [96,64]
      phase=@rgss_age/8
      @rgss_pause_arrow.src_rect.set(px+16*(phase%2),py+16*(phase/2),16,16)
      @rgss_pause_arrow.x=@x+@width/2-8;@rgss_pause_arrow.y=@y+@height-16
      @rgss_pause_arrow.opacity=@contents_opacity
    end
    c=@cursor_rect
    @rgss_cursor.visible=!!(has_skin && @openness==255 && c.width>0 && c.height>0)
    if @rgss_cursor.visible
      key=[@windowskin.rgss_id,@windowskin.rgss_revision,c.width,c.height]
      if key!=@rgss_cursor_key
        @rgss_cursor_bitmap.dispose if @rgss_cursor_bitmap
        @rgss_cursor_bitmap=Bitmap.new(c.width,c.height)
        sx,sy=$rgss_version==1 ? [128,64] : [64,64]
        rgss_skin_border(@rgss_cursor_bitmap,sx,sy,32,2)
        @rgss_cursor.bitmap=@rgss_cursor_bitmap;@rgss_cursor_key=key
      end
      dx=c.x-@ox;dy=c.y-@oy;left=[-dx,0].max;top=[-dy,0].max
      @rgss_cursor.x=@x+@padding+dx+left;@rgss_cursor.y=@y+@padding+dy+top
      @rgss_cursor.src_rect.set(left,top,[[iw-dx,c.width].min-left,0].max,[[ih-dy,c.height].min-top,0].max)
      @rgss_cursor.opacity=@active ? 255-([@rgss_age,32-@rgss_age].min*8) : 128
    end
  end
end

class Tilemap
  attr_accessor :viewport,:ox,:oy,:visible,:map_data,:tileset,:priorities,:flags,:passages
  attr_reader :bitmaps,:autotiles
  attr_accessor :flash_data

  def rgss_prepare_flashes(bounds)
    # The shared additive layer blends a 4-bit RGB tile between ground and
    # upper tiles. Keep the palette resident independently of the pulse clock.
    count=0
    if @flash_data && @flash_data.xsize>0 && @flash_data.ysize>0
      pulse=120-15*((@tick/4)%8-4).abs
      (bounds[1]...bounds[3]).each do |y|
        (bounds[0]...bounds[2]).each do |x|
          rgb=@flash_data[x % @flash_data.xsize,y % @flash_data.ysize] & 4095
          next if rgb==0
          @flash_palette ||= Bitmap.new(64,64)
          col,row=rgb%64,rgb/64
          unless @flash_colors[rgb]
            ink=Color.new((rgb>>8)*17,((rgb>>4)&15)*17,(rgb&15)*17)
            @flash_palette.set_pixel(col,row,ink)
            @flash_colors[rgb]=true
          end
          sprite=@flash_cells[count] ||= Sprite.new(@viewport)
          count+=1
          sprite.viewport=@viewport
          sprite.bitmap=@flash_palette unless sprite.bitmap.equal?(@flash_palette)
          sprite.src_rect.set(col,row,1,1)
          sprite.zoom_x=sprite.zoom_y=32;sprite.z=1;sprite.visible=true
          sprite.blend_type=1;sprite.opacity=pulse
          sprite.x=x*32-@ox;sprite.y=y*32-@oy
        end
      end
    end
    @flash_cells.pop.dispose while @flash_cells.size>count
  end
  def rgss_shadow(mask)
    unless @shadow_atlas
      @shadow_atlas=Bitmap.new(32,16*32)
      ink=Color.new(0,0,0,128)
      1.upto(15) do |bits|
        4.times do |quarter|
          if (bits & (1<<quarter))!=0
            @shadow_atlas.fill_rect((quarter%2)*16,bits*32+(quarter/2)*16,16,16,ink)
          end
        end
      end
    end
    [@shadow_atlas,0,mask]
  end
  def initialize(viewport=nil)
    @viewport=viewport;@visible=true;@ox=@oy=0;@bitmaps=Array.new(9);@autotiles=Array.new(7)
    @flash_cells=[];@flash_colors={}
    @cells=[];@patterns={};@tick=0;Graphics.managers << self
  end
  def dispose
    @flash_cells.each(&:dispose);@flash_cells.clear
    @flash_palette.dispose if @flash_palette
    @shadow_atlas.dispose if @shadow_atlas
    Graphics.managers.delete(self);@patterns.each_value(&:dispose);@patterns.clear;@cells.each(&:dispose);@cells.clear;@disposed=true
  end
  def disposed?; !!@disposed; end
  def update
    @tick+=1
    nil
  end
  def rgss_tile(id)
    if $rgss_version==1
      return nil if id<48
      return rgss_autotile(id) if id<384
      n=id-384;return [@tileset,n%8,n/8]
    end
    return nil if id==0
    if id<1024
      n=id%256
      return [@bitmaps[5+id/256],n%8+(n/128)*8,(n/8)%16]
    end
    if (1536...1664).include?(id)
      n=id-1536;return [@bitmaps[4],n%8,n/8]
    end
    return rgss_autotile(id) if (2048...8192).include?(id)
    raise "RGSS#{$rgss_version} unsupported tile #{id}"
  end
  def rgss_prepare
    if !@visible || !@map_data || (@viewport && (@viewport.disposed? || !@viewport.visible))
      @flash_cells.each{|s|s.visible=false};@flash_signature=nil
      @cells.each{|s|s.visible=false};@signature=nil;return
    end
    vp=@viewport
    w=vp ? vp.rect.width : Graphics.width;h=vp ? vp.rect.height : Graphics.height
    vx=vp ? vp.ox : 0;vy=vp ? vp.oy : 0
    bounds=[((@ox+vx)/32).clamp(0,@map_data.xsize),((@oy+vy)/32).clamp(0,@map_data.ysize),((@ox+vx+w+31)/32).clamp(0,@map_data.xsize),((@oy+vy+h+31)/32).clamp(0,@map_data.ysize)]
    if @flash_data || !@flash_cells.empty?
      signature=[@flash_data && @flash_data.object_id,@flash_data && @flash_data.rgss_revision,(@tick/4)%8,@ox,@oy,vp && vp.object_id,bounds]
      if @flash_signature!=signature
        rgss_prepare_flashes(bounds)
        @flash_signature=signature
      end
    else
      @flash_signature=nil
    end
    phase=$rgss_version==1 ? @tick/15 : @tick/30
    signature=[phase,@autotiles.map{|b|b && [b.rgss_id,b.rgss_revision]},@map_data.object_id,@map_data.rgss_revision,@ox,@oy,vp && vp.object_id,bounds,@tileset && @tileset.rgss_id,@bitmaps.map{|b|b && [b.rgss_id,b.rgss_revision]},@flags && @flags.rgss_revision,@passages && @passages.rgss_revision,@priorities && @priorities.rgss_revision]
    return if @signature==signature
    @signature=signature;count=0;@next_patterns={}
    layers=$rgss_version==3 && @map_data.zsize>=4 ? [0,1,3,2] : (0...[3,@map_data.zsize].min)
    top=bounds[1]
    top=[top-1,0].max if $rgss_version>=2 && (@oy+vy)%32<8
    layers.each do |z|
      (bounds[3]-1).downto(top) do |y|
        (bounds[0]...bounds[2]).each do |x|
          id=@map_data[x,y,z]
          if z==3
            mask=id & 15
            next if mask==0
            tile=rgss_shadow(mask)
          else
            tile=rgss_tile(id)
          end
          next unless tile
          bitmap,col,row,tile_height=tile;next unless bitmap && !bitmap.disposed?
          s=@cells[count] ||= Sprite.new(vp);count+=1
          s.viewport=vp;s.visible=true;s.bitmap=bitmap unless s.bitmap.equal?(bitmap)
          s.x=x*32-@ox;s.y=y*32-@oy;s.src_rect.set(col*32,row*32,32,tile_height || 32)
          if $rgss_version==1
            priority=@priorities ? @priorities[id].to_i : 0
            s.z=priority>0 ? s.y+(priority+1)*32 : 0
          else
            flags=@flags || @passages;s.z=z!=3 && flags && (flags[id].to_i & 16)!=0 ? 200 : 0
          end
        end
      end
    end
    @cells.pop.dispose while @cells.size>count
    @patterns.each{|k,b|b.dispose unless @next_patterns.key?(k)}
    @patterns=@next_patterns;@next_patterns=nil
  end
end
