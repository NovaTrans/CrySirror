# SPDX-License-Identifier: MPL-2.0
# Named records and inheritance used by Marshal 4.8. Accessors are versioned:
# the same class name can have a different schema in each editor.
module RPG
  if $rgss_version==1
    class Actor
      attr_accessor :armor1_fix, :armor1_id, :armor2_fix, :armor2_id, :armor3_fix, :armor3_id, :armor4_fix
      attr_accessor :armor4_id, :battler_hue, :battler_name, :character_hue, :character_name, :class_id, :exp_basis
      attr_accessor :exp_inflation, :final_level, :id, :initial_level, :name, :parameters, :weapon_fix
      attr_accessor :weapon_id
    end
    class Animation
      attr_accessor :animation_hue, :animation_name, :frame_max, :frames, :id, :name, :position
      attr_accessor :timings
    end
    class Animation::Frame
      attr_accessor :cell_data, :cell_max
    end
    class Animation::Timing
      attr_accessor :condition, :flash_color, :flash_duration, :flash_scope, :frame, :se
    end
    class Armor
      attr_accessor :agi_plus, :auto_state_id, :description, :dex_plus, :eva, :guard_element_set, :guard_state_set
      attr_accessor :icon_name, :id, :int_plus, :kind, :mdef, :name, :pdef
      attr_accessor :price, :str_plus
    end
    class Class
      attr_accessor :armor_set, :element_ranks, :id, :learnings, :name, :position, :state_ranks
      attr_accessor :weapon_set
    end
    class Class::Learning
      attr_accessor :level, :skill_id
    end
    class CommonEvent
      attr_accessor :id, :list, :name, :switch_id, :trigger
    end
    class Enemy
      attr_accessor :actions, :agi, :animation1_id, :animation2_id, :armor_id, :atk, :battler_hue
      attr_accessor :battler_name, :dex, :element_ranks, :eva, :exp, :gold, :id
      attr_accessor :int, :item_id, :maxhp, :maxsp, :mdef, :name, :pdef
      attr_accessor :state_ranks, :str, :treasure_prob, :weapon_id
    end
    class Enemy::Action
      attr_accessor :basic, :condition_hp, :condition_level, :condition_switch_id, :condition_turn_a, :condition_turn_b, :kind
      attr_accessor :rating, :skill_id
    end
    class Item
      attr_accessor :animation1_id, :animation2_id, :common_event_id, :consumable, :description, :element_set, :hit
      attr_accessor :icon_name, :id, :mdef_f, :menu_se, :minus_state_set, :name, :occasion
      attr_accessor :parameter_points, :parameter_type, :pdef_f, :plus_state_set, :price, :recover_hp, :recover_hp_rate
      attr_accessor :recover_sp, :recover_sp_rate, :scope, :variance
    end
    class MapInfo
      attr_accessor :expanded, :name, :order, :parent_id, :scroll_x, :scroll_y
    end
    class Skill
      attr_accessor :agi_f, :animation1_id, :animation2_id, :atk_f, :common_event_id, :description, :dex_f
      attr_accessor :element_set, :eva_f, :hit, :icon_name, :id, :int_f, :mdef_f
      attr_accessor :menu_se, :minus_state_set, :name, :occasion, :pdef_f, :plus_state_set, :power
      attr_accessor :scope, :sp_cost, :str_f, :variance
    end
    class State
      attr_accessor :agi_rate, :animation_id, :atk_rate, :auto_release_prob, :battle_only, :cant_evade, :cant_get_exp
      attr_accessor :dex_rate, :eva, :guard_element_set, :hit_rate, :hold_turn, :id, :int_rate
      attr_accessor :maxhp_rate, :maxsp_rate, :mdef_rate, :minus_state_set, :name, :nonresistance, :pdef_rate
      attr_accessor :plus_state_set, :rating, :restriction, :shock_release_prob, :slip_damage, :str_rate, :zero_hp
    end
    class System
      attr_accessor :actor_collapse_se, :battle_bgm, :battle_end_me, :battle_start_se, :battle_transition, :battleback_name, :battler_hue
      attr_accessor :battler_name, :buzzer_se, :cancel_se, :cursor_se, :decision_se, :edit_map_id, :elements
      attr_accessor :enemy_collapse_se, :equip_se, :escape_se, :gameover_me, :gameover_name, :load_se, :magic_number
      attr_accessor :party_members, :save_se, :shop_se, :start_map_id, :start_x, :start_y, :switches
      attr_accessor :test_battlers, :test_troop_id, :title_bgm, :title_name, :variables, :windowskin_name, :words
    end
    class System::TestBattler
      attr_accessor :actor_id, :armor1_id, :armor2_id, :armor3_id, :armor4_id, :level, :weapon_id
    end
    class System::Words
      attr_accessor :agi, :armor1, :armor2, :armor3, :armor4, :atk, :attack
      attr_accessor :dex, :equip, :gold, :guard, :hp, :int, :item
      attr_accessor :mdef, :pdef, :skill, :sp, :str, :weapon
    end
    class Tileset
      attr_accessor :autotile_names, :battleback_name, :fog_blend_type, :fog_hue, :fog_name, :fog_opacity, :fog_sx
      attr_accessor :fog_sy, :fog_zoom, :id, :name, :panorama_hue, :panorama_name, :passages
      attr_accessor :priorities, :terrain_tags, :tileset_name
    end
    class Troop
      attr_accessor :id, :members, :name, :pages
    end
    class Troop::Member
      attr_accessor :enemy_id, :hidden, :immortal, :x, :y
    end
    class Troop::Page
      attr_accessor :condition, :list, :span
    end
    class Troop::Page::Condition
      attr_accessor :actor_hp, :actor_id, :actor_valid, :enemy_hp, :enemy_index, :enemy_valid, :switch_id
      attr_accessor :switch_valid, :turn_a, :turn_b, :turn_valid
    end
    class Weapon
      attr_accessor :agi_plus, :animation1_id, :animation2_id, :atk, :description, :dex_plus, :element_set
      attr_accessor :icon_name, :id, :int_plus, :mdef, :minus_state_set, :name, :pdef
      attr_accessor :plus_state_set, :price, :str_plus
    end
  elsif $rgss_version==2
    class BaseItem
      attr_accessor :description, :icon_index, :id, :name, :note
    end
    class UsableItem < BaseItem
      attr_accessor :absorb_damage, :animation_id, :atk_f, :base_damage, :common_event_id, :damage_to_mp, :element_set
      attr_accessor :ignore_defense, :minus_state_set, :occasion, :physical_attack, :plus_state_set, :scope, :speed
      attr_accessor :spi_f, :variance
    end
    class Actor
      attr_accessor :armor1_id, :armor2_id, :armor3_id, :armor4_id, :auto_battle, :character_index, :character_name
      attr_accessor :class_id, :critical_bonus, :exp_basis, :exp_inflation, :face_index, :face_name, :fix_equipment
      attr_accessor :id, :initial_level, :name, :parameters, :pharmacology, :super_guard, :two_swords_style
      attr_accessor :weapon_id
    end
    class Animation
      attr_accessor :animation1_hue, :animation1_name, :animation2_hue, :animation2_name, :frame_max, :frames, :id
      attr_accessor :name, :position, :timings
    end
    class Animation::Frame
      attr_accessor :cell_data, :cell_max
    end
    class Animation::Timing
      attr_accessor :condition, :flash_color, :flash_duration, :flash_scope, :frame, :se
    end
    class Area
      attr_accessor :encounter_list, :id, :map_id, :name, :order, :rect
    end
    class Armor < BaseItem
      attr_accessor :agi, :atk, :auto_hp_recover, :def, :double_exp_gain, :element_set, :eva
      attr_accessor :half_mp_cost, :kind, :prevent_critical, :price, :spi, :state_set
    end
    class Class
      attr_accessor :armor_set, :element_ranks, :id, :learnings, :name, :position, :skill_name
      attr_accessor :skill_name_valid, :state_ranks, :weapon_set
    end
    class Class::Learning
      attr_accessor :level, :skill_id
    end
    class CommonEvent
      attr_accessor :id, :list, :name, :switch_id, :trigger
    end
    class Enemy
      attr_accessor :actions, :agi, :atk, :battler_hue, :battler_name, :def, :drop_item1
      attr_accessor :drop_item2, :element_ranks, :eva, :exp, :gold, :has_critical, :hit
      attr_accessor :id, :levitate, :maxhp, :maxmp, :name, :note, :spi
      attr_accessor :state_ranks
    end
    class Enemy::Action
      attr_accessor :basic, :condition_param1, :condition_param2, :condition_type, :kind, :rating, :skill_id
    end
    class Enemy::DropItem
      attr_accessor :armor_id, :denominator, :item_id, :kind, :weapon_id
    end
    class Item < UsableItem
      attr_accessor :consumable, :hp_recovery, :hp_recovery_rate, :mp_recovery, :mp_recovery_rate, :parameter_points, :parameter_type
      attr_accessor :price
    end
    class MapInfo
      attr_accessor :expanded, :name, :order, :parent_id, :scroll_x, :scroll_y
    end
    class Skill < UsableItem
      attr_accessor :hit, :message1, :message2, :mp_cost
    end
    class State < BaseItem
      attr_accessor :agi_rate, :atk_rate, :auto_release_prob, :battle_only, :def_rate, :element_set, :hold_turn
      attr_accessor :message1, :message2, :message3, :message4, :nonresistance, :offset_by_opposite, :priority
      attr_accessor :reduce_hit_ratio, :release_by_damage, :restriction, :slip_damage, :spi_rate, :state_set
    end
    class System
      attr_accessor :airship, :battle_bgm, :battle_end_me, :battler_hue, :battler_name, :boat, :edit_map_id
      attr_accessor :elements, :game_title, :gameover_me, :magic_number, :party_members, :passages, :ship
      attr_accessor :sounds, :start_map_id, :start_x, :start_y, :switches, :terms, :test_battlers
      attr_accessor :test_troop_id, :title_bgm, :variables, :version_id
    end
    class System::Terms
      attr_accessor :agi, :armor1, :armor2, :armor3, :armor4, :atk, :attack
      attr_accessor :cancel, :continue, :def, :equip, :escape, :fight, :game_end
      attr_accessor :gold, :guard, :hp, :hp_a, :item, :level, :level_a
      attr_accessor :mp, :mp_a, :new_game, :save, :shutdown, :skill, :spi
      attr_accessor :status, :to_title, :weapon, :weapon1, :weapon2
    end
    class System::TestBattler
      attr_accessor :actor_id, :armor1_id, :armor2_id, :armor3_id, :armor4_id, :level, :weapon_id
    end
    class System::Vehicle
      attr_accessor :bgm, :character_index, :character_name, :start_map_id, :start_x, :start_y
    end
    class Troop
      attr_accessor :id, :members, :name, :pages
    end
    class Troop::Member
      attr_accessor :enemy_id, :hidden, :immortal, :x, :y
    end
    class Troop::Page
      attr_accessor :condition, :list, :span
    end
    class Troop::Page::Condition
      attr_accessor :actor_hp, :actor_id, :actor_valid, :enemy_hp, :enemy_index, :enemy_valid, :switch_id
      attr_accessor :switch_valid, :turn_a, :turn_b, :turn_ending, :turn_valid
    end
    class Weapon < BaseItem
      attr_accessor :agi, :animation_id, :atk, :critical_bonus, :def, :dual_attack, :element_set
      attr_accessor :fast_attack, :hit, :price, :spi, :state_set, :two_handed
    end
  elsif $rgss_version==3
    class BaseItem
      attr_accessor :description, :features, :icon_index, :id, :name, :note
    end
    class UsableItem < BaseItem
      attr_accessor :animation_id, :damage, :effects, :hit_type, :occasion, :repeats, :scope
      attr_accessor :speed, :success_rate, :tp_gain
    end
    class EquipItem < BaseItem
      attr_accessor :etype_id, :params, :price
    end
    class Actor < BaseItem
      attr_accessor :character_index, :character_name, :class_id, :equips, :face_index, :face_name, :initial_level
      attr_accessor :max_level, :nickname
    end
    class Animation
      attr_accessor :animation1_hue, :animation1_name, :animation2_hue, :animation2_name, :frame_max, :frames, :id
      attr_accessor :name, :position, :timings
    end
    class Animation::Frame
      attr_accessor :cell_data, :cell_max
    end
    class Animation::Timing
      attr_accessor :condition, :flash_color, :flash_duration, :flash_scope, :frame, :se
    end
    class Armor < EquipItem
      attr_accessor :atype_id
    end
    class BaseItem::Feature
      attr_accessor :code, :data_id, :value
    end
    class Class < BaseItem
      attr_accessor :exp_params, :learnings, :params
    end
    class Class::Learning
      attr_accessor :level, :note, :skill_id
    end
    class CommonEvent
      attr_accessor :id, :list, :name, :switch_id, :trigger
    end
    class Enemy < BaseItem
      attr_accessor :actions, :battler_hue, :battler_name, :drop_items, :eva, :exp, :gold
      attr_accessor :hit, :params
    end
    class Enemy::Action
      attr_accessor :condition_param1, :condition_param2, :condition_type, :rating, :skill_id
    end
    class Enemy::DropItem
      attr_accessor :data_id, :denominator, :kind
    end
    class Item < UsableItem
      attr_accessor :consumable, :itype_id, :price
    end
    class MapInfo
      attr_accessor :expanded, :name, :order, :parent_id, :scroll_x, :scroll_y
    end
    class Skill < UsableItem
      attr_accessor :message1, :message2, :mp_cost, :required_wtype_id1, :required_wtype_id2, :stype_id, :tp_cost
    end
    class State < BaseItem
      attr_accessor :auto_removal_timing, :chance_by_damage, :max_turns, :message1, :message2, :message3, :message4
      attr_accessor :min_turns, :priority, :release_by_damage, :remove_at_battle_end, :remove_by_damage, :remove_by_restriction, :remove_by_walking
      attr_accessor :restriction, :steps_to_remove
    end
    class System
      attr_accessor :airship, :armor_types, :battle_bgm, :battle_end_me, :battleback1_name, :battleback2_name, :battler_hue
      attr_accessor :battler_name, :boat, :currency_unit, :edit_map_id, :elements, :game_title, :gameover_me
      attr_accessor :japanese, :magic_number, :opt_display_tp, :opt_draw_title, :opt_extra_exp, :opt_floor_death, :opt_followers
      attr_accessor :opt_slip_death, :opt_transparent, :opt_use_midi, :party_members, :ship, :skill_types, :sounds
      attr_accessor :start_map_id, :start_x, :start_y, :switches, :terms, :test_battlers, :test_troop_id
      attr_accessor :title1_name, :title2_name, :title_bgm, :variables, :version_id, :weapon_types, :window_tone
    end
    class System::Terms
      attr_accessor :basic, :commands, :etypes, :params
    end
    class System::TestBattler
      attr_accessor :actor_id, :equips, :level
    end
    class System::Vehicle
      attr_accessor :bgm, :character_index, :character_name, :start_map_id, :start_x, :start_y
    end
    class Tileset < BaseItem
      attr_accessor :flags, :mode, :tileset_names
    end
    class Troop
      attr_accessor :id, :members, :name, :pages
    end
    class Troop::Member
      attr_accessor :enemy_id, :hidden, :x, :y
    end
    class Troop::Page
      attr_accessor :condition, :list, :span
    end
    class Troop::Page::Condition
      attr_accessor :actor_hp, :actor_id, :actor_valid, :enemy_hp, :enemy_index, :enemy_valid, :switch_id
      attr_accessor :switch_valid, :turn_a, :turn_b, :turn_ending, :turn_valid
    end
    class UsableItem::Damage
      attr_accessor :critical, :element_id, :formula, :type, :variance
    end
    class UsableItem::Effect
      attr_accessor :code, :data_id, :value1, :value2
    end
    class Weapon < EquipItem
      attr_accessor :animation_id, :wtype_id
    end
  end
end

class RPG::Actor
  def initialize
    super
    @class_id=@initial_level=1
    @character_name=""
    if $rgss_version==3
      @nickname,@face_name="",""
      @max_level=99
      @character_index=@face_index=0
      @equips=Array.new(5,0)
      return
    end

    @id=@weapon_id=@armor1_id=@armor2_id=@armor3_id=@armor4_id=0
    @name=""
    @parameters=Table.new(6,100)
    if $rgss_version==1
      @final_level=99
      @exp_basis=@exp_inflation=30
      @battler_name=""
      @character_hue=@battler_hue=0
      @weapon_fix=@armor1_fix=@armor2_fix=@armor3_fix=@armor4_fix=false
      curves=[[500,50,1]]*2+[[50,5,1]]*4
    else
      @exp_basis,@exp_inflation=25,35
      @face_name=""
      @character_index=@face_index=0
      @two_swords_style=@fix_equipment=@auto_battle=false
      @super_guard=@pharmacology=@critical_bonus=false
      curves=[[400,50,1],[80,10,1]]+[[15,5,4]]*2+[[20,5,2]]*2
    end
    curves.each_with_index do |curve,kind|
      base,growth,divisor=curve
      (1..99).each{|level|@parameters[kind,level]=base+level*growth/divisor}
    end
  end
end

class RPG::Class::Learning
  def initialize
    @level=@skill_id=1
    @note="" if $rgss_version==3
  end
end

class RPG::Class
  def initialize
    super
    @learnings=[]
    if $rgss_version<3
      @name=""
      @id=@position=0
      @weapon_set,@armor_set=[],[]
      @element_ranks,@state_ranks=Table.new(1),Table.new(1)
      if $rgss_version==2
        @skill_name_valid=false
        @skill_name=""
      end
      return
    end
    @exp_params=[30,20,30,30]
    @params=Table.new(8,100)
    (1..99).each do |level|
      values=[400+50*level,80+10*level]+[15+5*level/4]*4+[30+5*level/2]*2
      values.each_with_index{|value,kind|@params[kind,level]=value}
    end
    [[23,0,1],[22,0,0.95],[22,1,0.05],[22,2,0.04],[41,1],[51,1],[52,1]].each do |args|
      @features << RPG::BaseItem::Feature.new(*args)
    end
  end
end

if $rgss_version==3
  class RPG::CommonEvent
    def autorun?; @trigger==1; end
    def parallel?; @trigger==2; end
  end
  class RPG::Class
    def exp_for_level(level)
      basis,extra,acc_a,acc_b=@exp_params
      (basis*(level-1)**(0.9+acc_a/250.0)*level*(level+1)/(6+level**2/50.0/acc_b)+(level-1)*extra).round
    end
  end
end

if $rgss_version >= 2
  class RPG::BaseItem
    def initialize
      @id = @icon_index = 0
      @name, @description, @note = "", "", ""
      @features = [] if $rgss_version == 3
    end
  end
  class RPG::Skill
    def initialize
      super
      @scope = 1
      @mp_cost = 0
      @message1, @message2 = "", ""
      if $rgss_version == 2
        @hit = 100
      else
        @stype_id = 1
        @tp_cost = @required_wtype_id1 = @required_wtype_id2 = 0
      end
    end
  end
  class RPG::Item
    def initialize
      super
      @scope = 7
      @price = 0
      @consumable = true
      if $rgss_version == 2
        @hp_recovery = @hp_recovery_rate = @mp_recovery = @mp_recovery_rate = 0
        @parameter_type = @parameter_points = 0
      else
        @itype_id = 1
      end
    end
  end
  class RPG::UsableItem
    def initialize
      super
      @scope = @occasion = @speed = @animation_id = 0
      if $rgss_version == 2
        @common_event_id = @base_damage = @atk_f = @spi_f = 0
        @variance = 20
        @physical_attack = @damage_to_mp = @absorb_damage = @ignore_defense = false
        @element_set, @plus_state_set, @minus_state_set = [], [], []
      else
        @success_rate = 100
        @repeats = 1
        @tp_gain = @hit_type = 0
        @damage = RPG::UsableItem::Damage.new
        @effects = []
      end
    end
    def for_opponent?; (1..6).include?(@scope); end
    def for_friend?; (7..11).include?(@scope); end
    def for_dead_friend?; @scope == 9 || @scope == 10; end
    def for_user?; @scope == 11; end
    def for_all?; [2, 8, 10].include?(@scope); end
    def battle_ok?; @occasion == 0 || @occasion == 1; end
    def menu_ok?; @occasion == 0 || @occasion == 2; end

    if $rgss_version == 2
      def for_one?; [1, 3, 4, 7, 9, 11].include?(@scope); end
      def for_two?; @scope == 5; end
      def for_three?; @scope == 6; end
      def dual?; @scope == 3; end
      def for_random?; (4..6).include?(@scope); end
      def need_selection?; [1, 3, 7, 9].include?(@scope); end
    else
      def for_one?; [1, 3, 7, 9, 11].include?(@scope); end
      def for_random?; (3..6).include?(@scope); end
      def number_of_targets; for_random? ? @scope - 2 : 0; end
      def need_selection?; [1, 7, 9].include?(@scope); end
      def certain?; @hit_type == 0; end
      def physical?; @hit_type == 1; end
      def magical?; @hit_type == 2; end
    end
  end
end

if $rgss_version == 3
  class RPG::UsableItem::Damage
    def initialize
      @type = @element_id = 0
      @formula = "0"
      @variance = 20
      @critical = false
    end

    def none?; @type == 0; end
    def to_hp?; [1, 3, 5].include?(@type); end
    def to_mp?; [2, 4, 6].include?(@type); end
    def recover?; @type == 3 || @type == 4; end
    def drain?; @type == 5 || @type == 6; end
    def sign; recover? ? -1 : 1; end

    # Formula source belongs to the project. Evaluate in the guest VM where
    # its battlers, variable table and the game's own Ruby methods are live.
    def eval(a, b, v)
      value = Kernel.eval(@formula)
      [0, value].max * sign
    rescue StandardError
      0
    end
  end
  class RPG::Item
    def key_item?; @itype_id == 2; end
  end
end


if $rgss_version == 3
  class RPG::Animation
    def to_screen?; @position == 3; end
  end
  class RPG::BaseItem::Feature
    def initialize(code=0, id=0, value=0)
      @code, @data_id, @value = code, id, value
    end
  end
  class RPG::UsableItem::Effect
    def initialize(code=0, id=0, first=0, second=0)
      @code, @data_id, @value1, @value2 = code, id, first, second
    end
  end
  class RPG::EquipItem
    def initialize
      super
      @price = @etype_id = 0
      @params = Array.new(8, 0)
    end
  end
  class RPG::Weapon
    def initialize
      super
      @wtype_id = @animation_id = 0
      @features << RPG::BaseItem::Feature.new(31,1) << RPG::BaseItem::Feature.new(22)
    end
    def performance; @params.inject(0,:+) + @params[2] + @params[4]; end
  end
  class RPG::Armor
    def initialize
      super
      @atype_id, @etype_id = 0, 1
      @features << RPG::BaseItem::Feature.new(22,1)
    end
    def performance; @params.inject(0,:+) + @params[3] + @params[5]; end
  end
end
