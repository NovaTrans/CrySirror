# SPDX-License-Identifier: MPL-2.0
# Each Ruby VM has its own Windows-style environment. The single default
# directory is resolved lazily in the installation's private save capability.
module RGSSHost
  class Environment
    def [](name)
      value=RGSSHost.call(:win32_environment,"ruby_read",normalize(name))
      value && value.freeze
    end
    def []=(name,value)
      key=normalize(name)
      unless value.nil?
        value=value.to_str
        raise ArgumentError,"environment value contains null" if value.include?("\0")
      end
      raise ArgumentError,"invalid environment entry" unless RGSSHost.call(:win32_environment,"ruby_write",key,value)
      value
    end
    def key?(name); !self[name].nil?; end
    alias has_key? key?
    def delete(name)
      previous=self[name]
      self[name]=nil
      return yield(name) if previous.nil? && block_given?
      previous
    end
    private
    def normalize(name)
      name=name.to_str
      raise ArgumentError,"invalid environment variable" if name.empty? || name.include?("=") || name.include?("\0")
      name
    end
  end
end
ENV=RGSSHost::Environment.new

# Translate the Alt+Enter chord to the shared player's window request.
class Win32API
  def initialize(library,function,arguments,result)
    shape=arguments.is_a?(Array) ? arguments.join : arguments
    @registry=["advapi32","advapi32.dll"].include?(library.downcase)
    @result=result
    @arity=shape.size
    # Scoped plug-in mappings take precedence over a game DLL of that name.
    if ["screenshot","screenshot.dll"].include?(library.downcase) &&
        function=="Screenshot" && shape.downcase=="llllpll" && result==""
      @function=function
    else
      @function=RGSSHost.call(:win32_resolve,library,function,shape,result)
    end
    raise NotImplementedError,"RGSS Win32API #{[library,function,shape,result].inspect}" unless @function
  end
  # Ruby's Win32API converts the 32-bit return register with INT2NUM (1.8)
  # or a signed C long/int (1.9): integer results are signed.
  def call(*args)
    value=call_raw(*args)
    if value.is_a?(Integer) && value>=0x80000000 && value<=0xffffffff && "lLnNiI".include?(@result.to_s[0,1].to_s) && @result.to_s.size==1
      value-0x100000000
    else
      value
    end
  end
  def call_raw(*args)
    raise ArgumentError,"Win32API argument count" unless args.size==@arity
    return RGSSHost.call(:win32_registry,@function,*args) if @registry
    case @function
    when "FindFirstFileA","FindFirstFileW","FindNextFileA","FindNextFileW","FindClose",
         "GetFileAttributesA","GetFileAttributesW",
         "CreateDirectoryA","CreateDirectoryW","GetCurrentDirectoryA","GetCurrentDirectoryW",
         "GetDriveTypeA","GetDriveTypeW","GetFullPathNameA","GetFullPathNameW",
         "GetLogicalDrives","GetSystemDirectoryA","GetWindowsDirectoryA","RemoveDirectoryA",
         "RemoveDirectoryW","SetCurrentDirectoryA","SetCurrentDirectoryW"
      RGSSHost.call(:win32_directories,@function,@result,*args)
    when "CreateEventA","SetEvent","ResetEvent","PulseEvent","WaitForSingleObject","WaitForMultipleObjects"
      RGSSHost.call(:win32_events,@function,@result,*args)
    when "_lopen","_lclose","_lread","_hread","_llseek","SetFilePointer","GetFileSize","GetFileType","SetEndOfFile",
         "NtReadFile","CreateFileA","CreateFileW","ReadFile","WriteFile","CloseHandle","FlushFileBuffers"
      RGSSHost.call(:win32_files,@function,@result,*args)
    when "__p__environ","_initialize_narrow_environment","_get_initial_narrow_environment",
         "GetEnvironmentStrings","GetEnvironmentStringsW","FreeEnvironmentStringsA","FreeEnvironmentStringsW",
         "GetEnvironmentVariableA","GetEnvironmentVariableW","SetEnvironmentVariableA","SetEnvironmentVariableW"
      RGSSHost.call(:win32_environment,@function,*args)
    when "LocalAlloc","LocalFree","GlobalAlloc","GlobalFree","GlobalFlags","GlobalHandle","GlobalLock","GlobalUnlock","GlobalSize","GlobalReAlloc",
         "GetProcessHeap","HeapCreate","HeapDestroy","HeapAlloc","HeapReAlloc","HeapSize","HeapFree","HeapValidate","HeapCompact","HeapWalk","malloc","calloc","free"
      RGSSHost.call(:win32_heap,@function,*args)
    when "lstrcpyA","lstrcpyW","lstrcpynA","lstrcatA"
      value=RGSSHost.call(:win32_memory,@function,@result,*args)
      raise ArgumentError,"NULL pointer given" if value.nil?
      value
    when "PathRemoveFileSpecA","IsBadReadPtr","IsBadWritePtr","IsBadCodePtr","VirtualAlloc","VirtualLock","VirtualUnlock","VirtualFree","VirtualProtect","VirtualQuery","memcmp","memcpy","memset","strlen","RtlMoveMemory","RtlZeroMemory","RtlFillMemory","RtlCompareMemory"
      RGSSHost.call(:win32_memory,@function,@result,*args)
    when "GetLastError","InternetOpenA","InternetConnectA","InternetOpenUrlA","HttpQueryInfoA","InternetReadFile","InternetCloseHandle"
      RGSSHost.call(:win32_internet,@function,*args)
    when "GetAsyncKeyState","GetKeyState"
      raise ArgumentError unless args.size==1
      RGSSHost.call(:vk,args[0],@function=="GetAsyncKeyState" ? 1 : 0)
    when "GetPrivateProfileStringA","GetPrivateProfileStringW","GetPrivateProfileIntA","GetPrivateProfileIntW",
         "GetProfileStringW","GetProfileIntW","WritePrivateProfileStringA","WriteProfileStringW"
      RGSSHost.call(:win32_profile,@function,@result,*args)
    when "Screenshot"
      x,y,width,height,name,handle,format=args
      raise ArgumentError,"invalid RGSS window" unless handle==1
      image=Graphics.snap_to_bitmap
      begin
        RGSSHost.call(:screenshot,image.rgss_id,x,y,width,height,name,format)
      ensure
        image.dispose
      end
      0
    else
      RGSSHost.call(:win32_call,@function,@result,*args)
    end
  end
end
module RGSSHost
  def self.ini_value(section,key,fallback)
    inside=false
    File.open("Game.ini","rb").read.each_line do |line|
      line=line.strip
      if line.start_with?("[") && line.end_with?("]")
        inside=line.byteslice(1,line.bytesize-2).downcase==section.downcase
      elsif inside && line.include?("=")
        k,v=line.split("=",2)
        return v.strip if k.strip.downcase==key.downcase
      end
    end
    fallback
  end
  def self.key_event(key,down)
    if key==18
      @alt=down
    else
      RGSSHost.call(:fullscreen) if down && @alt && !@enter
      @enter=down
    end
  end
end
module FileTest
  def self.exist?(name); File.exist?(name); end
end
class Dir
  def self.glob(pattern)
    path=pattern.tr("\\","/")
    split=path.rindex("/")
    prefix=split ? path[0,split+1] : ""
    mask=split ? path[split+1..-1] : path
    raise ArgumentError,"unsupported RGSS directory pattern #{path}" if prefix.include?("*") || prefix.include?("?") || mask.include?("[") || mask.include?("{")
    regex=Regexp.new("^"+Regexp.escape(mask).gsub("\\*",".*").gsub("\\?",".")+"$")
    entries=RGSSHost.call(:entries,prefix.empty? ? "" : prefix[0...-1])
    entries.select{|n|regex.match(n)}.sort.map{|n|prefix+n}
  end
  class << self;alias [] glob;end
end
class Tone
  attr_reader :red,:green,:blue,:gray
  def initialize(r=0,g=0,b=0,gray=0);set(r,g,b,gray);end
  def set(r,g=0,b=0,gray=0)
    r,g,b,gray=r.to_a if r.is_a?(Tone)
    self.red=r;self.green=g;self.blue=b;self.gray=gray;self
  end
  def red=(v);@red=v.to_f.clamp(-255,255);end
  def green=(v);@green=v.to_f.clamp(-255,255);end
  def blue=(v);@blue=v.to_f.clamp(-255,255);end
  def gray=(v);@gray=v.to_f.clamp(0,255);end
  def to_a;[@red,@green,@blue,@gray];end
  def ==(v);v.is_a?(Tone) && v.to_a==to_a;end
  def _dump(depth);to_a.pack("E4");end
  def self._load(bytes);new(*bytes.unpack("E4"));end
end
class RPG::ME < RPG::AudioFile
  def play;@name.empty? ? self.class.stop : Audio.me_play("Audio/ME/"+@name,@volume,@pitch);end
  def self.stop;Audio.me_stop;end
  def self.fade(ms);Audio.me_fade(ms);end
end unless $rgss_version==1
module Audio
  def self.setup_midi;RGSSHost.call(:setup_midi);end if $rgss_version==3
  def self.me_stop; RGSSHost.call(:stop,2,0);end
  def self.me_fade(ms); RGSSHost.call(:stop,2,ms);end
  def self.me_play(name,vol=100,pitch=100); RGSSHost.call(:audio,2,name,vol,pitch,0);end
end

class IOError < StandardError;end unless defined?(IOError)
class EOFError < IOError;end unless defined?(EOFError)
class SystemCallError < StandardError;end unless defined?(SystemCallError)
module Errno
  class ENOENT < ::SystemCallError;end
  class EINVAL < ::SystemCallError;end
end
module Graphics
  def self.play_movie(filename);RGSSHost.call(:movie,filename,width,height);end if $rgss_version==3
  def self.frame_reset;RGSSHost.call(:clock_reset);end
  if $rgss_version>=2
    def self.resize_screen(w,h)
      w=w.to_i.clamp(1,640);h=h.to_i.clamp(1,480)
      RGSSHost.call(:resize,w,h)
      @width,@height=w,h
      nil
    end
  end
end

class File
  def self.rename(old_name,new_name);RGSSHost.call(:rename,old_name,new_name);0;end
  def self.delete(name);RGSSHost.call(:unlink,name);1;end
end
class Dir
  def self.mkdir(name);RGSSHost.call(:mkdir,name);0;end
end
class Bitmap
  def radial_blur(angle,division)
    RGSSHost.call(:radial_blur,rgss_id,angle,division)
    self
  end unless $rgss_version==1
  def blur;RGSSHost.call(:blur,rgss_id);self;end unless $rgss_version==1
end
module Graphics
  if $rgss_version>=2
    def self.fadeout(frames)
      start=brightness
      frames.times{|i|self.brightness=start*(frames-i-1)/frames;update}
    end
    def self.fadein(frames)
      start=brightness
      frames.times{|i|self.brightness=start+(255-start)*(i+1)/frames;update}
    end
  end
end

class Viewport
  def tone=(value);tone.set(value);end
  def color=(value);color.set(value);end
  def tone;@tone ||= Tone.new;end
  def rgss_tone;@tone unless !@tone || (@tone.gray==0 && @tone.red==0 && @tone.green==0 && @tone.blue==0);end
  def rgss_watch_color
    unless @watch_color || disposed?
      Graphics.managers << self
      @watch_color=true
    end
  end
  def color
    rgss_watch_color
    @color ||= Color.new
  end
  def rgss_flash_hidden?; @flash_ticks && @flash_ticks>0 && !@flash; end
  def flash(ink,time)
    rgss_watch_color
    @flash=ink && ink.dup;@flash_ticks=@flash_time=[time.to_i,0].max
  end
  def update
    @flash_ticks-=1 if @flash_ticks && @flash_ticks>0
    nil
  end
  def rgss_overlay?(sprite); sprite.equal?(@overlay);end
  def rgss_prepare
    ink=@flash_ticks && @flash_ticks>0 ? @flash : @color
    if ink && ink.alpha>0 && !disposed?
      unless @overlay
        @overlay=Sprite.new(self);@overlay.bitmap=Bitmap.new(1,1)
      end
      @overlay.bitmap.set_pixel(0,0,ink) if @last_ink!=ink.to_a
      @last_ink=ink.to_a;@overlay.visible=true;@overlay.x=ox;@overlay.y=oy
      @overlay.zoom_x=rect.width;@overlay.zoom_y=rect.height;@overlay.z=2147483600
      @overlay.opacity=@flash_ticks && @flash_ticks>0 ? 255*@flash_ticks/@flash_time : 255
    elsif @overlay
      @overlay.visible=false
    end
  end
  alias rgss_dispose_viewport dispose
  def dispose
    Graphics.managers.delete(self) if @watch_color
    if @overlay;@overlay.bitmap.dispose;@overlay.dispose;@overlay=nil;end
    rgss_dispose_viewport
  end
end

class Plane < Sprite
  def rgss_draw
    return if disposed? || !visible || !bitmap || bitmap.disposed? || opacity<=0 || zoom_x<=0 || zoom_y<=0
    return if viewport && (!viewport.visible || viewport.disposed? || viewport.rgss_flash_hidden?)
    clip=viewport ? viewport.rect.to_a : [0,0,Graphics.width,Graphics.height]
    return if clip[2]<=0 || clip[3]<=0
    t=@tone
    vt=viewport && viewport.rgss_tone
    # A viewport tone applies after the plane's own tone and color.
    own=(t && t.to_a!=[0,0,0,0]) || (@color && @color.alpha>0)
    vstage=vt && own ? vt.to_a : []
    t=vt if vt && vstage.empty?
    RGSSHost.call(:plane,@rgss_id,bitmap.rgss_id,*clip,ox+(viewport ? viewport.ox : 0),oy+(viewport ? viewport.oy : 0),zoom_x,zoom_y,viewport ? viewport.z : z,viewport ? z : 0,opacity,blend_type,*(t ? t.to_a : [0,0,0,0]),*(@color ? @color.to_a : [0,0,0,0]),*vstage)
  end
end

class Bitmap
  if $rgss_version>=2
    def gradient_fill_rect(*args)
      r=RGSSHost.rect_args(args);a,b,vertical=args
      RGSSHost.call(:gradient,rgss_id,*r,*a.to_a,*b.to_a,vertical ? 1 : 0)
      self
    end
  end
end
module FileTest
  def self.directory?(name);RGSSHost.call(:directory,name);end
end
class File
  def mtime;raise IOError,"closed stream" if closed?;File.mtime(@name);end
  def self.directory?(name);FileTest.directory?(name);end
  def <<(value)
    write(value.to_s)
    self
  end
  def self.mtime(name);Time.at(RGSSHost.call(:mtime,name)/1000.0);end
end
