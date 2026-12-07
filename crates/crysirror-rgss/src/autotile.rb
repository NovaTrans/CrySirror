# SPDX-License-Identifier: MPL-2.0
# Decode the editor's shape ordinal as exposed sides (west,north,east,south)
# and diagonal notches (clockwise from top left). Source coordinates are
# expressed in 16-pixel quarters of the appropriate edition's source block.
module RGSSAutotile
  def self.floor(shape,xp)
    raise RangeError,"floor shape #{shape}" unless (0...48).include?(shape)
    return [[0,0],[1,0],[0,1],[1,1]] if shape==47
    sides=0;notches=0
    if shape<16
      notches=shape
    elsif shape<32
      side=(shape-16)/4;sides=1<<side
      free_corners=[[1,2],[2,3],[3,0],[0,1]][side]
      free_corners.each_with_index{|corner,n|notches |= 1<<corner if (shape & (1<<n))!=0}
    elsif shape<34
      sides=shape==32 ? 5 : 10
    elsif shape<42
      corner=(shape-34)/2
      sides=(1<<corner)|(1<<((corner+1)%4))
      notches=1<<((corner+2)%4) if shape.odd?
    else
      sides=[7,11,13,14,15][shape-42]
    end
    [[0,0,0],[1,0,1],[0,1,3],[1,1,2]].map do |dx,dy,corner|
      if (notches & (1<<corner))!=0
        [dx+(xp ? 4 : 2),dy]
      else
        horizontal=sides & 5;vertical=sides & 10
        x=(horizontal==5 ? dx*4 : (horizontal==0 ? 2 : (horizontal==1 ? 0 : 4)))+dx
        y=(vertical==10 ? dy*4 : (vertical==0 ? 2 : (vertical==2 ? 0 : 4)))+2+dy
        xp ? [x,y] : [[0,1,2,1,2,3][x],[0,1,2,3,4,3,4,5][y]]
      end
    end
  end
  def self.wall(shape)
    raise RangeError,"wall shape #{shape}" unless (0...16).include?(shape)
    [0,1,2,3].map do |q|
      dx=q%2;dy=q/2
      x=dx==0 ? ((shape & 1)==0 ? 2 : 0) : ((shape & 4)==0 ? 1 : 3)
      y=dy==0 ? ((shape & 2)==0 ? 2 : 0) : ((shape & 8)==0 ? 1 : 3)
      [x,y]
    end
  end
end

class Tilemap
  def rgss_autotile(id)
    xp=$rgss_version==1
    shape=id%48
    if xp
      source=@autotiles[id/48-1]
      return nil unless source
      if source.height==32
        col=(@tick/15)%[source.width/32,1].max
        return [source,col,0]
      end
      x=(@tick/15)%[source.width/96,1].max*96; y=0;kind=:floor
    else
      # VX tile IDs start at 2048, which is not a multiple of 48.
      num=(id-2048)/48;shape=(id-2048)%48
      if num<16
        source=@bitmaps[0]
        ani=@tick/30
        if num<4
          x=(num<2 ? [0,2,4,2][ani%4] : 6)*32;y=(num%2)*96;kind=:floor
        else
          x=((num%8)/4)*256;y=((num/8)*2+(num%4)/2)*96
          if num.odd?
            kind=:fall;x+=192;y+=(ani%3)*32
          else
            kind=:floor;x+=[0,2,4,2][ani%4]*32
          end
        end
      elsif num<48
        source=@bitmaps[1];n=num-16;x=n%8*64;y=n/8*96;kind=:floor
        table=$rgss_version==2 ? n%8==7 : (@flags && (@flags[id].to_i & 128)!=0)
        kind=:table if table
      elsif num<80
        source=@bitmaps[2];n=num-48;x=n%8*64;y=n/8*64;kind=:wall
      elsif num<128
        source=@bitmaps[3];n=num-80;row=n/8;x=n%8*64;y=(row/2*5+(row%2)*3)*32;kind=row.even? ? :floor : :wall
      else
        raise "invalid VX autotile #{id}"
      end
    end
    return nil unless source && !source.disposed?
    key=[source.rgss_id,source.rgss_revision,x,y,kind,shape]
    baked=@next_patterns[key] || @patterns[key]
    unless baked
      raise "visible RGSS pattern limit" if @next_patterns.size>=1024
      baked=Bitmap.new(32,kind==:table ? 40 : 32)
      if kind==:fall
        raise RangeError,"waterfall shape" unless shape<4
        [((shape&1)==0 ? 2 : 0),((shape&2)==0 ? 1 : 3)].each_with_index do |sx,i|
          baked.blt(i*16,0,source,Rect.new(x+sx*16,y,16,32))
        end
      else
        cells=kind==:wall ? RGSSAutotile.wall(shape) : RGSSAutotile.floor(shape,xp)
        cells.each_with_index do |(sx,sy),i|
          dx=i%2*16;dy=i/2*16
          if kind==:table && i>=2 && sy!=3
            # The face starts halfway down the lower quarter and extends
            # eight pixels into the following row. Inner corners reveal a
            # different supporting right quarter beneath the face.
            base_x=(sy==1 && i==3) ? (sx^2) : sx
            baked.blt(dx,dy,source,Rect.new(x+base_x*16,y+48,16,16))
            dy+=8
          end
          baked.blt(dx,dy,source,Rect.new(x+16*sx,y+16*sy,16,16))
        end
      end
    end
    @next_patterns[key]=baked
    [baked,0,0,baked.height]
  end
end
