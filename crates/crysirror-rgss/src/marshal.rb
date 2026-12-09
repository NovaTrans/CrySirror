# SPDX-License-Identifier: MPL-2.0
# RGSS uses successive independent Marshal 4.8 streams in a single save slot.
# The symbol and object tables restart at each dump/load, not at each field.
module RGSSHost
  class Buffer
    attr_reader :pos
    def initialize(data="")
      @data=data.dup; RGSSHost.call(:binary,@data,true); @pos=0
    end
    def read(count=nil)
      if count
        raise ArgumentError if count<0
        return nil if @pos>=@data.bytesize && count>0
      end
      out=@data.byteslice(@pos,count || @data.bytesize) || ""
      @pos+=out.bytesize
      out
    end
    def write(s)
      s=s.to_s
      n=s.bytesize
      return 0 if n==0
      raise IOError,"RGSS save limit" if @pos+n>33554432
      @data << ("\0"*(@pos-@data.bytesize)) if @pos>@data.bytesize
      if @pos==@data.bytesize
        @data << s
      else
        tail=@data.byteslice(@pos+n,@data.bytesize) || ""
        @data=@data.byteslice(0,@pos)+s+tail
        RGSSHost.call(:binary,@data,true)
      end
      @pos+=n
      n
    end
    def data; @data; end
    def seek(offset,origin)
      base=case origin
      when 0; 0
      when 1; @pos
      when 2; @data.bytesize
      else; raise Errno::EINVAL,"seek origin"
      end
      dest=base+offset.to_int
      raise Errno::EINVAL,"negative file position" if dest<0
      @pos=dest
      0
    end
    def eof?; @pos>=@data.bytesize; end
  end
  def self.resolve_class(n)
    n.to_s.split("::").inject(Object){|parent,part|parent.const_get(part)}
  end
end
class File
  def self.exist?(name); RGSSHost.call(:exists,name); end
  class << self; alias exists? exist?; end
  def self.open(name,mode="r")
    f=new(name,mode)
    return f unless block_given?
    begin
      result=yield f
      f.close unless f.closed?
      result
    ensure
      f.abort unless f.closed?
    end
  end
  def initialize(name,mode="r")
    @name=name
    raise ArgumentError,"unsupported RGSS file mode #{mode}" unless /\A[rwa](?:b?\+?|\+b)\z/.match(mode)
    action=mode.byteslice(0,1)
    @append=action=="a"
    @writing=action!="r" || mode.include?("+")
    @reading=action=="r" || mode.include?("+")
    exists=File.exist?(name) unless action=="w"
    raise Errno::ENOENT,name if action=="r" && !exists
    @dirty=action=="w" || (@append && !exists)
    @buffer=RGSSHost::Buffer.new(action=="w" || !exists ? "" : RGSSHost.call(:read,name))
    @buffer.seek(0,2) if @append && (!@reading || $rgss_version<3)
    @closed=false
  end
  def read(n=nil)
    raise IOError unless @reading && !@closed
    n=n.to_int if n
    return nil if n==0 && @short_read && $rgss_version<3
    result=@buffer.read(n)
    @short_read=n.nil? || (n>0 && (result.nil? || result.bytesize<n)) unless n==0
    result
  end
  def write(s)
    raise IOError unless @writing && !@closed
    @buffer.seek(0,2) if @append
    @short_read=false
    n=@buffer.write(s)
    @dirty=true if n>0
    n
  end
  SEEK_SET=0
  SEEK_CUR=1
  SEEK_END=2
  def seek(offset,origin=SEEK_SET)
    raise IOError if @closed
    result=@buffer.seek(offset,origin)
    @short_read=false
    result
  end
  def pos=(offset);seek(offset);offset;end
  def rewind;seek(0);end
  def pos;raise IOError if @closed;@buffer.pos;end
  alias tell pos
  def eof?;raise IOError if @closed;@buffer.eof?;end
  def close
    raise IOError if @closed
    RGSSHost.call(:write,@name,@buffer.data) if @dirty
    @closed=true
    nil
  end
  def abort; @closed=true;nil;end
  def closed?; @closed; end
end

module Marshal
  MAJOR_VERSION=4
  MINOR_VERSION=8
  class Reader
    def initialize(io); @io=io; @symbols=[]; @objects=[]; end
    def raw(n)
      raise ArgumentError,"invalid Marshal size" unless n>=0 && n<=33554432
      s=@io.read(n); raise EOFError,"short Marshal data" unless s && s.bytesize==n
      s
    end
    def byte; raw(1).getbyte(0); end
    def long
      n=byte; n-=256 if n>127
      return 0 if n==0
      return n-5 if n>=5
      return n+5 if n<=-5
      v=0; n.abs.times{|i|v|=byte<<(i*8)}
      n<0 ? v-(1<<(8*n.abs)) : v
    end
    def count
      n=long; raise ArgumentError,"invalid Marshal collection" unless (0..262144).include?(n)
      n
    end
    def keep(x)
      raise ArgumentError,"Marshal object count" if @objects.size>=262144
      @objects << x; x
    end
    def ref(list,n)
      raise ArgumentError,"invalid Marshal link" unless n>=0 && n<list.size
      list[n]
    end
    def value(depth=0)
      raise ArgumentError,"Marshal nesting" if depth>128
      d=depth+1
      tag=raw(1)
      case tag
      when "0" then nil
      when "T" then true
      when "F" then false
      when "i" then long
      when "@" then ref(@objects,long)
      when ";" then ref(@symbols,long)
      when ":"
        name=raw(long).to_sym; @symbols << name; name
      when "\""
        s=raw(long); RGSSHost.call(:binary,s,true); keep(s)
      when "["
        a=keep([]); count.times{a << value(d)}; a
      when "{","}"
        h=keep({});count.times{k=value(d);h[k]=value(d)}
        h.default=value(d) if tag=="}"; h
      when "c","m"
        klass=RGSSHost.resolve_class(raw(long))
        expected=tag=="c" ? klass.is_a?(Class) : klass.is_a?(Module) && !klass.is_a?(Class)
        raise TypeError,"Marshal class/module mismatch" unless expected
        keep(klass)
      when "U"
        obj=keep(RGSSHost.resolve_class(value(d)).allocate)
        obj.send(:marshal_load,value(d));obj
      when "o"
        obj=keep(RGSSHost.resolve_class(value(d)).allocate)
        count.times{key=value(d);obj.instance_variable_set(key,value(d))};obj
      when "I"
        obj=value(d)
        count.times do
          key=value(d); v=value(d)
          if key==:E && obj.is_a?(String)
            obj.force_encoding(v ? "UTF-8" : "US-ASCII") if $rgss_version==3
          elsif key==:encoding && obj.is_a?(String)
            raise ArgumentError,"unsupported Marshal encoding #{v}" unless ["UTF-8","ASCII-8BIT","US-ASCII"].include?(v)
            obj.force_encoding(v) if $rgss_version==3
          else
            obj.instance_variable_set(key,v)
          end
        end
        obj
      when "u"
        klass=RGSSHost.resolve_class(value(d)); keep(klass._load(raw(long)))
      when "f"
        s=raw(long)
        keep(case s; when "nan" then 0.0/0.0; when "inf" then 1.0/0.0; when "-inf" then -1.0/0.0; else s.to_f; end)
      when "l"
        sign=raw(1); raise ArgumentError unless ["+","-"].include?(sign)
        n=count; x=0; raw(n*2).bytes.each_with_index{|v,i|x|=v<<(8*i)};keep(sign=="-" ? -x : x)
      else
        raise ArgumentError,"unsupported Ruby Marshal type at #{@io.pos-1}"
      end
    end
    def header; raise TypeError,"Marshal version" unless raw(2)=="\x04\x08"; end
  end
  class Writer
    def initialize(io); @io=io; @symbols={}; @objects={}; end
    def bytes(s); @io.write(s); end
    def byte(n); bytes([n & 255].pack("C")); end
    def long(n)
      if n==0
        byte(0)
      elsif n>0 && n<123
        byte(n+5)
      elsif n<0 && n> -124
        byte(n-5)
      else
        neg=n<0; tail=neg ? -1 : 0; list=[]
        until n==tail
          list << (n & 255); n >>= 8
        end
        raise RangeError unless list.size<=4
        byte(neg ? -list.size : list.size); bytes(list.pack("C*"))
      end
    end
    def sized(s); long(s.bytesize);bytes(s); end
    def value(obj,depth=0)
      raise ArgumentError,"Marshal nesting" if depth>128
      d=depth+1
      case obj
      when nil then bytes("0");return
      when true then bytes("T");return
      when false then bytes("F");return
      when Symbol
        if @symbols.key?(obj)
          bytes(";");long(@symbols[obj])
        else
          @symbols[obj]=@symbols.size;bytes(":");sized(obj.to_s)
        end
        return
      when Integer
        if obj>=-(1<<30) && obj<(1<<30)
          bytes("i");long(obj);return
        end
      end
      id=obj.object_id
      if @objects.key?(id)
        bytes("@");long(@objects[id]);return
      end
      raise ArgumentError,"Marshal object count" if @objects.size>=262144
      @objects[id]=@objects.size
      case obj
      when Module
        name=obj.name
        raise TypeError,"anonymous class/module" if !name || name.empty?
        bytes(obj.is_a?(Class) ? "c" : "m");sized(name)
      when String
        encoding=$rgss_version==3 && obj.encoding!=Encoding::BINARY
        bytes("I") if encoding
        bytes("\"");sized(obj)
        if encoding; long(1);value(:E,d);value(obj.encoding==Encoding::UTF_8,d);end
      when Array
        bytes("[");long(obj.size);obj.each{|v|value(v,d)}
      when Hash
        raise TypeError,"cannot dump hash with default proc" if obj.default_proc
        has_default=!obj.default.nil?
        bytes(has_default ? "}" : "{");long(obj.size)
        obj.each{|k,v|value(k,d);value(v,d)};value(obj.default,d) if has_default
      when Float
        s=if obj.nan?; "nan"; elsif obj.infinite?; obj>0 ? "inf" : "-inf"; else obj.to_s;end
        bytes("f");sized(s)
      when Integer
        n=obj.abs; words=[]
        until n==0; words << (n & 65535); n >>=16; end
        bytes("l");bytes(obj<0 ? "-" : "+");long(words.size);bytes(words.pack("v*"))
      else
        name=RGSSHost.call(:class_name,obj)
        raise TypeError,"unsupported Marshal object" if !name || obj.is_a?(Proc) || obj.is_a?(File) || ([Bitmap,Sprite,Viewport,Window,Tilemap]+(defined?(Fiber) ? [Fiber] : [])).any?{|k|obj.is_a?(k)}
        if obj.respond_to?(:marshal_dump,true)
          bytes("U");value(name.to_sym,d);value(obj.send(:marshal_dump),d)
        elsif obj.respond_to?(:_dump,true)
          bytes("u");value(name.to_sym,d);sized(obj.send(:_dump,-1))
        else
          bytes("o");value(name.to_sym,d);fields=obj.instance_variables.map { |n| n.to_sym };long(fields.size)
          fields.each{|key|value(key,d);value(obj.instance_variable_get(key),d)}
        end
      end
    end
  end
  def self.dump(obj,io=nil)
    out=io || RGSSHost::Buffer.new
    w=Writer.new(out);w.bytes("\x04\x08");w.value(obj)
    io || out.data
  end
  def self.load(source)
    reader=Reader.new(source.is_a?(String) ? RGSSHost::Buffer.new(source) : source)
    reader.header; reader.value
  end
end
module Kernel
  def load_data(path); File.open(path,"rb"){|f|Marshal.load(f)}; end
  def save_data(obj,path); File.open(path,"wb"){|f|Marshal.dump(obj,f)}; end
end

class Table
  attr_reader :xsize,:ysize,:zsize,:rgss_revision
  def dimensions(dims)
    raise ArgumentError unless (1..3).include?(dims.size)
    sizes=dims.map do |n|
      raise TypeError unless n.respond_to?(:to_int)
      [0,n.to_int].max
    end
    width,height,depth=sizes+[1,1]
    raise RangeError,"Table size" if width*height*depth>4194304
    [width,height,depth]
  end
  private :dimensions
  def initialize(*dims)
    @xsize,@ysize,@zsize=dimensions(dims)
    @rank=dims.size
    @rgss_revision=0
    @data=Array.new(@xsize*@ysize*@zsize,0)
  end
  def initialize_copy(src)
    @data=src.instance_variable_get(:@data).dup
  end
  def resize(*dims)
    w,h,d=dimensions(dims)
    return nil if [w,h,d,@rank]==[@xsize,@ysize,@zsize,dims.length]
    next_cells=Array.new(w*h*d,0)
    span=[w,@xsize].min
    if span>0 && !next_cells.empty? && !@data.empty?
      [d,@zsize].min.times do |z|
        [h,@ysize].min.times do |y|
          next_cells[(z*h+y)*w,span]=@data[(z*@ysize+y)*@xsize,span]
        end
      end
    end
    @rank=dims.size
    @xsize,@ysize,@zsize,@data=w,h,d,next_cells
    @rgss_revision+=1
    nil
  end
  def index(x,y=0,z=0)
    return nil unless x>=0 && y>=0 && z>=0 && x<@xsize && y<@ysize && z<@zsize
    (z*@ysize+y)*@xsize+x
  end
  def [](*coords); i=index(*coords); i && @data[i]; end
  def []=(*args)
    v=args.pop.to_i & 65535; i=index(*args); if i; @data[i]=(v>=32768 ? v-65536 : v); @rgss_revision+=1; end
  end
  def _dump(depth); [@rank,@xsize,@ysize,@zsize,@data.size].pack("V5")+@data.pack("v*"); end
  def self._load(s)
    raise ArgumentError,"short Table" if s.bytesize<20
    rank,x,y,z,n=s.byteslice(0,20).unpack("V5")
    raise ArgumentError,"invalid Table" unless (1..3).include?(rank) && n==x*y*z && n<=4194304 && s.bytesize==20+2*n && (rank>=2 || y==1) && (rank>=3 || z==1)
    t=new(*[x,y,z].first(rank));t.instance_variable_set(:@data,s.byteslice(20,n*2).unpack("v*").map{|v|v>=32768 ? v-65536 : v});t
  end
end
