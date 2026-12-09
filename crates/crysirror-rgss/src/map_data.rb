# SPDX-License-Identifier: MPL-2.0
# Marshal restores named RGSS database classes before the project's scripts
# inspect their ivars. Keep version-specific data attached to the Ruby object.
module RPG
  class AudioFile
    attr_accessor :name,:volume,:pitch
    def initialize(name="",volume=100,pitch=100);@name,@volume,@pitch=name,volume,pitch;end
  end
  if $rgss_version!=1
    class BGM < AudioFile
      attr_reader :pos if $rgss_version==3
      def play(pos=0)
        self.class.remember(self)
        @name.empty? ? Audio.bgm_stop : ($rgss_version==3 ? Audio.bgm_play("Audio/BGM/"+@name,@volume,@pitch,pos) : Audio.bgm_play("Audio/BGM/"+@name,@volume,@pitch))
      end
      def self.remember(sound);@last=sound.dup;end
      def self.last
        copy=(@last || new).dup
        copy.instance_variable_set(:@pos,Audio.bgm_pos) if $rgss_version==3
        copy
      end
      def replay;play(@pos || 0);end if $rgss_version==3
      def self.stop; @last=nil;Audio.bgm_stop;end
      def self.fade(ms); Audio.bgm_fade(ms);end
    end
    class BGS < AudioFile
      attr_reader :pos if $rgss_version==3
      def play(pos=0)
        self.class.remember(self)
        @name.empty? ? Audio.bgs_stop : ($rgss_version==3 ? Audio.bgs_play("Audio/BGS/"+@name,@volume,@pitch,pos) : Audio.bgs_play("Audio/BGS/"+@name,@volume,@pitch))
      end
      def self.remember(sound);@last=sound.dup;end
      def self.last
        copy=(@last || new).dup
        copy.instance_variable_set(:@pos,Audio.bgs_pos) if $rgss_version==3
        copy
      end
      def replay;play(@pos || 0);end if $rgss_version==3
      def self.stop; @last=nil;Audio.bgs_stop;end
      def self.fade(ms); Audio.bgs_fade(ms);end
    end
    class SE < AudioFile
      def play; Audio.se_play("Audio/SE/"+@name,@volume,@pitch) unless @name.empty?;end
      def self.stop; Audio.se_stop;end
    end
  end
  class EventCommand
    attr_accessor :code,:indent,:parameters
    def initialize(code=0,indent=0,parameters=[]);@code,@indent,@parameters=code,indent,parameters;end
  end
  class MoveCommand
    attr_accessor :code,:parameters
    def initialize(code=0,parameters=[]);@code,@parameters=code,parameters;end
  end
  class MoveRoute
    attr_accessor :repeat,:skippable,:list
    attr_accessor :wait if $rgss_version!=1
    def initialize
      @repeat=true;@skippable=false;@wait=false if $rgss_version!=1
      @list=[MoveCommand.new]
    end
  end
  class Event
    attr_accessor :id,:name,:x,:y,:pages
    def initialize(x,y);@id=0;@name="";@x,@y=x,y;@pages=[Page.new];end
    class Page
      attr_accessor :condition,:graphic,:move_type,:move_speed,:move_frequency,:move_route,:walk_anime,:step_anime,:direction_fix,:through,:trigger,:list
      if $rgss_version==1;attr_accessor :always_on_top;else;attr_accessor :priority_type;end
      def initialize
        @condition=Condition.new;@graphic=Graphic.new;@move_type=0;@move_speed=@move_frequency=3
        @move_route=MoveRoute.new;@walk_anime=true;@step_anime=@direction_fix=@through=false
        if $rgss_version==1;@always_on_top=false;else;@priority_type=1;end
        @trigger=0;@list=[EventCommand.new]
      end
      class Graphic
        attr_accessor :tile_id,:character_name,:direction,:pattern
        if $rgss_version==1;attr_accessor :character_hue,:opacity,:blend_type;else;attr_accessor :character_index;end
        def initialize
          @tile_id=0;@character_name="";@direction=2
          if $rgss_version==1;@character_hue=@blend_type=@pattern=0;@opacity=255
          else;@character_index=0;@pattern=1;end
        end
      end
      class Condition
        attr_accessor :switch1_valid,:switch2_valid,:variable_valid,:self_switch_valid,:switch1_id,:switch2_id,:variable_id,:variable_value,:self_switch_ch
        attr_accessor :actor_valid,:item_valid,:actor_id,:item_id if $rgss_version!=1
        def initialize
          @switch1_valid=@switch2_valid=@variable_valid=@self_switch_valid=false
          @switch1_id=@switch2_id=@variable_id=1;@variable_value=0;@self_switch_ch="A"
          if $rgss_version!=1;@actor_valid=@item_valid=false;@actor_id=@item_id=1;end
        end
      end
    end
  end
  class Map
    attr_accessor :width,:height,:autoplay_bgm,:bgm,:autoplay_bgs,:bgs,:encounter_list,:encounter_step,:data,:events
    attr_accessor :tileset_id if $rgss_version!=2
    attr_accessor :scroll_type,:disable_dashing,:parallax_name,:parallax_loop_x,:parallax_loop_y,:parallax_sx,:parallax_sy,:parallax_show if $rgss_version!=1
    attr_accessor :display_name,:specify_battleback,:battleback1_name,:battleback2_name,:note if $rgss_version==3
    def initialize(width,height)
      @width,@height=width,height;@autoplay_bgm=@autoplay_bgs=false
      @encounter_list=[];@encounter_step=30;@events={};@tileset_id=1 if $rgss_version!=2
      @bgm=$rgss_version==1 ? AudioFile.new : BGM.new
      @bgs=$rgss_version==1 ? AudioFile.new("",80) : BGS.new("",80)
      if $rgss_version!=1
        @scroll_type=@parallax_sx=@parallax_sy=0;@disable_dashing=@parallax_loop_x=@parallax_loop_y=@parallax_show=false;@parallax_name=""
      end
      if $rgss_version==3
        @display_name="";@specify_battleback=false;@battleback1_name="";@battleback2_name="";@note=""
      end
      @data=Table.new(width,height,$rgss_version==3 ? 4 : 3)
    end
    if $rgss_version==3
      class Encounter
        attr_accessor :troop_id,:weight,:region_set
        def initialize;@troop_id=1;@weight=10;@region_set=[];end
      end
    end
  end
end
