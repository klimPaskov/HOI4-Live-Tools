#!/bin/zsh
# test_offline.sh [EXE_1_19_4_1] [EXE_1_19_3] [EXE_1_20_0_0] [EXE_1_20_1_0]: the module's scanner run over the game's executable FILES, checked
# against values found by hand in the disassembly and against the external runtime's tables (native/src/game.rs
# MACOS layout: idler_global 0x372afc0, gs_vtable 0x35044e8, idler_vtable 0x35089d8). Never touches a running game.
# Also the load test: the module injected into a stand-in x86_64 host (not the game) through DYLD_INSERT_LIBRARIES.
cd "${0:A:h}"
# The executables are the owner's game files and stay outside the repository: pass them as arguments, or set
# HOI4_VERSIONS (a folder with 1.19.4.1-f584/hoi4.bin and 1.19.3-c01a/hoi4.bin) and HOI4_V120 (the 1.20.0.0 macOS
# executable; optional).
NEW=${1:-$HOI4_VERSIONS/1.19.4.1-f584/hoi4.bin}
OLD=${2:-$HOI4_VERSIONS/1.19.3-c01a/hoi4.bin}
V120=${3:-$HOI4_V120}
V1201=${4:-$HOI4_V1201} # engineer 131: the 1.20.1.0 macOS executable (optional; its code sits at the 1.20.0.0 addresses)
V1202=${5:-$HOI4_V1202} # 1.20.2.0 1ca0 (AA9181B3): code moved; the 1.20.1 expectations with each moved address
V1203=${6:-$HOI4_V1203} # 1.20.3.0 e297 open beta (A7252CC4): code moved again; the 1.20.2 expectations with each moved address
# --beta checks the two 1.20.3 images independently of the older fixtures.
if [[ $1 == --beta ]]; then
  [[ -f $2 && -f $3 ]] || { echo "usage: test_offline.sh --beta EXE_7728 EXE_9926"; exit 2; }
  V1203=$2
  V9926=$3
else
  V9926=${7:-$HOI4_V9926}
  [ -f "$NEW" ] && [ -f "$OLD" ] || { echo "usage: test_offline.sh EXE_1_19_4_1 EXE_1_19_3 [EXE_1_20_0_0] (or set HOI4_VERSIONS)"; exit 2; }
fi
S1=(auth_slot=0x98 speed_type_id=0x2f42 speed_payload=0x24 speed_field=0x47c speed_range=5 speed_gs_global=0x10372b040 forbid_desc=0x103715808)
# stage 2 (hand-found in the 1.19.4.1 disassembly, 23 Nov e68): 5 command types on; the UI's validity slot; Post's
# executing byte; the per-frame gate's player-tag field; a line's factories; a region's id
S2=(valid_slot=0x50 exec_flag=0x624 player_tag=0x4d8 line_factories=0xe8 region_id=0x58)
# (engineer 82, 24 Nov: construction = the map click's AddConstruction (its own constructor, one click each, mode 2), the
#  row's RemoveConstruction and the view's SetProductionLinePlacement; the building reference's template offsets (real +0x18,
#  province count +0x26c, id +8) and location ids (state +0x40, province +0x9c) from the game's reference constructors,
#  hand-checked in both disassemblies)
# (engineer 79, 24 Nov: politics = CAddIdea / CReplaceIdea by the politics view's own constructors, ideas by exact class 5CIdea)
# (engineer 79, 24 Nov: research = CSetResearchCommand by the research view's own constructor, the template by exact class
#  19CTechnologyTemplate, flags (0, 1, 0) as the slot-selected click and the factory)
# (engineer 79, 24 Nov: holds = the area-defence order as the battle-plan map tool's state click posts it,
#  CEditAreaDefenseStateCommand by the tool's own constructor (1.20 0x10094a330, UI 0x1025b7f80); the area kind, the order's
#  state list +0xe0/+0xec and settings +0xf8 from the click's own execution; hand-checked in both disassemblies)
# (bridge c9 slice 4, 9 Dec: the own armies read: the code-scanned facts resolve the same on 1.19.4.1 and 1.20.x; only
#  1.20.0.0 and 1.20.1.0 have a verified layout for the rest, so 1.19.4.1 stays off (army_ok=0, fail closed))
# (bridge c9 slice 2, 9 Dec: picks.focus needs the focus facts: the start button's rules and the reason the game gives,
#  each from the code that decides (the research notes); the same offsets on 1.19.4.1 and 1.20.x)
# (engineer 76, 24 Nov: events = the answer of an open event, CSelectEventOptionCommand built by the event window's own
#  constructor; the window's fields from its option click, the option test from its per-frame update (a CEventWindow
#  virtual), the pending-event records from the answer's authorisation slot; hand-checked in both disassemblies: 1.20 click
#  0x101a91d60, update 0x101a94bb0, test 0x1005f4d00, pending lookup 0x1006fe050)
# (engineer 75, 24 Nov: units = army structure, 8 types: COrderGroupCommand (new army) by its UI constructor, Assign into an
#  existing army, SetArmyLeader, SetOrderGroupName (std::string), ArmyGroup / AssignToArmyGroup / RemoveFromArmyGroup,
#  DeleteOrderGroup; a division's theatre +0x298 from the new-army card's getter, a group's parent +0x1b0 from Assign's
#  execution; hand-checked in both disassemblies)
# (engineer 74, 24 Nov: orders2 = the rest of the battle plan, 8 types, and the front/allocator/division facts; hand-checked
#  in both disassemblies: NewRoot exec stores the front handle/section at +0x228/+0x230, the range setter +0x238/+0x240,
#  CTheatre fronts +0x50, CFront sections +0x58 id +8, a section's provinces +0x30 -> id +0x9c, Assign's CUnit cast hint 0x10
#  and army +0xc0, the array allocate slot 0x10 at 13k growth sites)
# (engineer 85, 24 Nov: navy = the mission bar's selection (one command), merge, a fleet's region add/remove, its admiral,
#  task forces into a fleet; hand-checked in both disassemblies: UI mission 1.20 0x101dc9930, merge 0x101dca940;
#  doctrine = the officer corps view's grand doctrine and subdoctrine picks (nested class names, UI 1.20 0x101051db0))
# (engineer 125, 28 Nov: justify (generate_war_goal: type pointer +0x88, state list +0x70, the war goal type database
#  list +0x40 / count +0x4c / token +0x8 from the action's own reader and lookup) and the expeditionary force (an allocated
#  division list +0x70, proven by the volunteers' element serializer) join the buildable rows; hand-checked in 1.20.0.0)
# (engineer 132, 28 Nov: the licence request (request_licensed_production: two empty handle lists +0x70 / +0x88 and the byte
#  +0xa0 from its own constructor; the first list's elements cast to CEquipmentVariant by the action's own validity) and the
#  one-tag list (call_ally, join_ally: the enemy's tag appended to the int list +0x70 by their constructors) join the
#  buildable rows; hand-checked in 1.20.0.0: 0x100fc9ad0, 0x100fca35d, 0x100fa28f0, 0x100fac3c0)
# (engineer 127, 28 Nov: leader = CLearnTraitCommand, a general's assignable trait (factory 1.20 0x100956440, constructor
#  0x10094d730 (cmd, leader, trait)); the trait by key from the leader trait database its own reader resolves through
#  (GOT 1.20 0x10347aca8 / 1.19.4.1 0x103476ca8, list +0x58, count +0x64, token +0x8); hand-checked in both disassemblies)
# (engineer 144, 29 Nov: ability.trigger = CTriggerAbilityCommand (0x68: tag +0x24, the key as a std::string +0x28, the
#  leaders' handles +0x40 count +0x4c, ONE command for the selection); stage2_on 93 -> 94)
# (engineer 159, 29 Nov: railway.build = CBuildRailwayCommand (0x48: tag +0x24, the province path as a CPdxArray<int>
#  +0x28 count +0x34, the target level +0x40, the queue placement +0x44; factory 1.20 0x10022e870, 1.19.4.1 0x10022e130);
#  stage2_on 94 -> 95)
# (engineer 144, 29 Nov: occupation.state_law = CSetStateOverrideOccupationPolicyCommand (0x48: tag +0x24, state id +0x28
#  left unwritten by the factory, the law key as a libc++ std::string +0x30, long form past 22 characters); stage2_on +1 (93 with lend-lease))
# (engineer 136, 28 Nov: exercise.set = COrderSetTrainingCommand (0x30: the orders group's handle +0x24, start +0x2c, stop at
#  the maximum +0x2d; factory 1.20 0x100956390), type 13215 in 1.19.4.1, 1.20.0 and 1.20.1)
# (engineer 136, 28 Nov: faction2 = NFactions::CUpdateIntelligenceAdvisorSlotCommand (0x38: tag +0x24, advisor pointer +0x28,
#  slot +0x30; factory 1.20 0x100f32590), CAddFactionProgramCommand (0x30: facility handle +0x24, tag +0x2c; 0x100f32260),
#  CFactionAttachScientistCommand (0x38: facility +0x24, scientist +0x2c; 0x100f32390); the advisors country +0xd98 -> +0x40
#  (count +0xc, character +0x10, token +0x14, slot string +0x70), the slots faction +0x700 -> +0x90 x0x178 (4; holder +8), the
#  joint research faction +0x690 (handles +0x8, count +0x14, a facility's handle +0x8); the same in 1.19.4.1, 1.20.0, 1.20.1)
# (engineer 133, 28 Nov: cfocus.set = CSetContinuousFocusCommand (0x30: tag +0x24, the focus by pointer +0x28, resolved by
#  name through the continuous focus database: GOT 1.20 0x10347ad30 / 1.19.4.1 0x103476d30, items +0x30, count +0x3c, name
#  hash +0x10, name +0x18), cfocus.drop = CDropContinuousFocusCommand (0x28: tag +0x24); stage2_on 85 -> 87)
# (engineer 133, 28 Nov: decrypt.start = CStartStopDecryptionCommand (0x30: tag +0x24, target tag +0x28, start byte +0x2c;
#  factory 1.20 0x1008f1e80, 1.19.4.1 0x1008f0e70), decrypt.activate = CActivateActiveDecryptionBonuses (0x30: tag +0x24,
#  target tag +0x28; factory 1.20 0x1008f1ed0); the object the target's own CCountry)
# (engineer 131, 28 Nov: faction.goal = NFactions::CAddFactionGoalCommand (0x38, tag +0x24, goal pointer +0x28; factory 1.20
#  0x100f32540, 1.19.4.1 0x100f2f270): the goal by key from the goal database its own reader resolves through (a token hash
#  table: entries +0x30, mask +0x3c, extra probes +0x40, entry 0x18 = distance +4, token +8, goal +0x10) and the faction's
#  goal list its "can do" walks (country +0xd30 -> +0x2c0 -> +0x500/+0x50c, entry 0x440); faction.spymaster =
#  CBecomeSpyMasterCommand (0x28, tag +0x24 only; factory 1.20 0x1008f1a10), the object the player's own CCountry)
# (engineer 131, 28 Nov: leader.promote = CPromoteUnitLeaderCommand (0x30, leader handle +0x24, factory 1.20 0x100b41800,
#  1.19.4.1 0x100b406d0), the leader list's Promote button's command; the same resolver/owner as learn_trait)
# (engineer 122, 28 Nov: the diplomacy catalog = every RTTI subclass of CDiplomaticAction (43 on 1.19.4.1 and 1.20), 12 more
#  buildable as family diplomacy2 by the hand-written rows' shapes; type ids hand-checked in the 1.20.0.0 constructors)
# stage 2, the next families (engineer 71, 24 Nov; hand-found in both disassemblies, identical payloads): the rest of
# air (split, merge, disband, attach, detach; a region by id the way EnableMission's own check reads it: gamestate
# +0x2a8 array, +0x2b4 count; the army cast's typeinfo COrdersGroup)
S2N=(regions_arr=0x2a8 regions_cnt=0x2b4 on:airwing.split=1 on:airwing.merge=1 on:airwing.disband=1 on:airwing.attach=1 on:airwing.detach=1
     type:airwing.split=12231 type:airwing.merge=12234 type:airwing.disband=13651 type:airwing.attach=14636 type:airwing.detach=14637 on:airwing.region=1 type:airwing.region=12222
     on:production2.add_line=1 on:production2.priority=1 type:production2.add_line=13101 type:production2.priority=12147
     on:orders.delete=1 on:orders.execute=1 on:orders.set_path=1 on:orders.new_front=1 type:orders.delete=12351
     type:orders.execute=12352 type:orders.set_path=12345 type:orders.new_front=13095 orders_ok=1 order_id_off=0x214
     order_provs_off=0x70 order_divs_off=0x1e0 order_children_off=0x1c8 group_lists_off=0x98
     order_div_get_slot=0x28 order_div_alive=0xc order_div_sub=0xb8
     on:orders2.new_root=1 on:orders2.assign=1 on:orders2.unassign=1 on:orders2.fallback=1 on:orders2.edit_root=1
     on:orders2.invasion_target=1 on:orders2.paradrop_target=1 on:orders2.paradrop_source=1 on:orders2.invasion_source=1 on:orders2.spearhead=1 type:orders2.new_root=13096
     type:orders2.assign=12350 type:orders2.unassign=12365 type:orders2.fallback=13271 type:orders2.edit_root=13097
     type:orders2.invasion_target=12661 type:orders2.paradrop_target=12730 type:orders2.paradrop_source=12729 type:orders2.invasion_source=12643 type:orders2.spearhead=13095
     fronts_ok=1 group_parent_off=0x40 theatre_fronts_off=0x50 front_sections_off=0x58 section_provs_off=0x30 province_id_off=0x9c
     root_front_off=0x228 root_range_off=0x238 alloc_slot=0x10 unit_group_off=0xc0 unit_hint=0x10
     on:units.new_army=1 on:units.transfer=1 on:units.leader=1 on:units.rename=1 on:units.army_group_new=1
     on:units.to_army_group=1 on:units.from_army_group=1 on:units.delete_group=1 type:units.new_army=11983 type:units.transfer=12350
     type:units.leader=12369 type:units.rename=13563 type:units.army_group_new=14433 type:units.to_army_group=14470
     type:units.from_army_group=14471 type:units.delete_group=12366 unit_theatre_off=0x298 group_parent_ptr_off=0x1b0
     on:picks.focus=1 type:picks.focus=13245 focus_ok=1 focus_offs=0x13010f811080188 focus_groups=0x4e004ec04f80504
     focus_done=0x5800646810 focus_cap=0x52c0d300310
     on:events.answer=1 type:events.answer=10645 events_ok=1 win_event_off=0x60 win_open_off=0x330 win_flag_off=0xff4
     ev_opts_off=0x310 opt_index_off=0x1c0 pend_arr_off=0x518 pend_from_off=0x18 win_recipient_off=0x78 on:decisions.take=1 type:decisions.take=14345 on:advisors.add=1 type:advisors.add=19564 on:advisors.replace=1 type:advisors.replace=19563
     on:diplomacy.guarantee=1 on:diplomacy.military_access=1 on:diplomacy.offer_military_access=1 on:diplomacy.non_aggression=1
     on:diplomacy.improve_relations=1 on:diplomacy.declare_war=1 type:diplomacy.declare_war=10545 diplo_ok=1 diplo_war_ok=1
     diplo_date_off=0x428 diplo_act_date_off=0x40 wg_holder_off=0xd30 wg_list_off=0x68 wg_count_off=0x74 wg_target_off=0x3c
     act_type:diplomacy.guarantee=0x28da act_type:diplomacy.military_access=0x2934 act_type:diplomacy.offer_military_access=0x2fc8
     act_type:diplomacy.non_aggression=0x2fbc act_type:diplomacy.improve_relations=0x2cd7 act_type:diplomacy.declare_war=0x277f
     act_size:diplomacy.guarantee=0x70 act_size:diplomacy.declare_war=0x78 act_goal_off:diplomacy.declare_war=0x6c
     on:diplomacy.send_volunteers=1 on:diplomacy.recall_volunteers=1 on:diplomacy.send_attache=1 act_type:diplomacy.send_volunteers=0x3415
     act_type:diplomacy.recall_volunteers=0x2e3a act_type:diplomacy.send_attache=0x38d9 act_units:diplomacy.send_volunteers=0x709002
     act_units:diplomacy.recall_volunteers=0x709004 act_units:diplomacy.send_attache=0
     on:diplomacy.lend_lease=1 act_type:diplomacy.lend_lease=0x314a act_size:diplomacy.lend_lease=0x140 act_pools:diplomacy.lend_lease=0x8000c00100
     diplo_classes=43 diplo_buildable=17 wgt_offs=0x404c08 on:diplomacy2.generate_war_goal=1 act_type:diplomacy2.generate_war_goal=0x341b
     act_goal_off:diplomacy2.generate_war_goal=0x88 act_units:diplomacy2.generate_war_goal=0x700000 on:diplomacy2.send_expeditionary_force=1
     act_type:diplomacy2.send_expeditionary_force=0x33fe act_units:diplomacy2.send_expeditionary_force=0x700000 on:diplomacy2.embargo=1 act_type:diplomacy2.embargo=0x3274
     act_type:diplomacy2.docking_rights=0x3afa act_type:diplomacy2.request_access_to_license_production=0x4b99
     act_type:diplomacy2.peace_proposal=0x30ba
     on:diplomacy2.request_licensed_production=1 act_type:diplomacy2.request_licensed_production=0x37bf
     act_units:diplomacy2.request_licensed_production=0x700000 act_goal_off:diplomacy2.request_licensed_production=0x88
     act_offs:diplomacy2.request_licensed_production=0xa0 on:diplomacy2.call_ally=1 act_type:diplomacy2.call_ally=0x2fc9
     act_units:diplomacy2.call_ally=0x700000 on:diplomacy2.join_ally=1 act_type:diplomacy2.join_ally=0x355f act_units:diplomacy2.join_ally=0x700000
     on:raids.execute=1 on:raids.cancel=1 type:raids.execute=19194 type:raids.cancel=19209
     on:holds.area_defense=1 type:holds.area_defense=13873 holds_ok=1 holds_kind=5 holds_area_off=0xe0 holds_area_cnt=0xec
     holds_setting_off=0xf8 on:construction.add=1 type:construction.add=12151 on:construction.remove=1 type:construction.remove=13088
     on:construction.move=1 type:construction.move=17412 build_ok=1 build_tmpl=0x1800026c08 build_loc=0x40009c
     on:training.create=1 type:training.create=13479 on:training.series=1 type:training.series=13483 on:training.add_lines=1
     type:training.add_lines=13484 on:training.location=1 type:training.location=13481 on:training.deploy=1
     type:training.deploy=13600 on:training.remove=1 type:training.remove=13601 train_ok=1 train_offs=0xd180018 on:research.start=1 type:research.start=12144 on:politics.add=1 type:politics.add=12303 on:politics.replace=1 type:politics.replace=13017
     on:mio.queue_trait=1 type:mio.queue_trait=16412 on:mio.unlock_trait=1 type:mio.unlock_trait=14495 on:mio.policy=1
     type:mio.policy=16260 on:mio.line=1 type:mio.line=14496 mio_ok=1 mio_list=0xd100130013c mio_pol=0x1480154
     mio_org=0x10000380170 mio_scalars=0x10801100114 mio_traits=0x1200138014400f0 mio_tree=0x2800340380 mio_gate=0x7000740090
     on:navy.mission=1 type:navy.mission=12272 on:navy.merge=1 type:navy.merge=13176 on:navy.add_region=1
     type:navy.add_region=12274 on:navy.remove_region=1 type:navy.remove_region=12275 on:navy.leader=1 type:navy.leader=12370
     on:navy.assign=1 type:navy.assign=15165 on:doctrine.grand=1 type:doctrine.grand=16777 conf:doctrine.grand=0x7f
     on:doctrine.sub=1 type:doctrine.sub=16779 conf:doctrine.sub=0x7f on:projects.start=1 type:projects.start=16402
     conf:projects.start=0x7f on:projects.stop=1 type:projects.stop=16403 conf:projects.stop=0x7f on:projects.attach=1
     type:projects.attach=16398 conf:projects.attach=0x7f on:projects.unattach=1 type:projects.unattach=16399
     conf:projects.unattach=0x7f on:move.division=1 type:move.division=10402 act_offs:move.division=0xc18243050
     on:railway.build=1 type:railway.build=19705 conf:railway.build=0x7f)
S2_1194=(focus_can_start=0x1013f5b00 army_ok=0 army_scan=0x4180420013800c0 army_max=0x2700268 army_vt=0x1034ace60 army_group_vt=0x103516c40 on:ability.trigger=1 type:ability.trigger=14513 on:occupation.state_law=1 type:occupation.state_law=15324 act_fill:diplomacy.lend_lease=0x1011e1f60 diplo_accept_fn=0x100f8aaf0 diplo_accept_slot=0x228 on:exercise.set=1 type:exercise.set=13215 on:faction2.intel_slot=1 type:faction2.intel_slot=10500 on:faction2.program=1 type:faction2.program=12711 on:faction2.attach_scientist=1 type:faction2.attach_scientist=10513 f2_adv=0xd98400c10140070 f2_slots=0x700009001780408 f2_prog=0x69000081408 on:cfocus.set=1 type:cfocus.set=14048 on:cfocus.drop=1 type:cfocus.drop=14050 cf_got=0x103476d30 cf_offs=0x303c1018 on:decrypt.start=1 type:decrypt.start=19064 on:decrypt.activate=1 type:decrypt.activate=19072 on:faction.goal=1 type:faction.goal=19604 on:faction.spymaster=1 type:faction.spymaster=19119 fg_got=0x103476ea8 fg_hash=0x303c4018040810 fg_list=0xd3002c00500050c fg_stride=0x440 on:promote.leader=1 type:promote.leader=13306 trait_got=0x103476ca8 trait_offs=0x5800640008 on:leader.learn_trait=1 type:leader.learn_trait=14525 mio_fns=0x101ed5ba0 ctor:construction.add=0x1001f9740 ctor:politics.add=0x1002059f0 ctor:politics.replace=0x1002096b0 ctor:research.start=0x1001fff00 ctor:holds.area_defense=0x100949320 diplo_make_cmd=0x100f80940 diplo_country_of=0x101277b90 diplo_date_vt=0x103503020 ctor:diplomacy.guarantee=0x100f99c60 ctor:diplomacy.declare_war=0x100f8bce0 ctor:events.answer=0x1005ecc00 events_vt_window=0x1035e5c40 events_avail=0x1005f4230 ctor:units.new_army=0x1009287a0 ctor:units.leader=0x100946ae0 ctor:units.rename=0x100926280 ctor:units.army_group_new=0x100929ed0 ctor:units.to_army_group=0x10092b5f0 ctor:units.from_army_group=0x10092c110 orders_vt=0x103512bf0 orders_lookup=0x10095a510 ctor:orders.set_path=0x1009355a0 ctor:orders.new_front=0x100940c60 ctor:production2.add_line=0x1001eef30 ctor:airwing.merge=0x100a24a70 ctor:airwing.disband=0x100a27100 ctor:airwing.attach=0x100a28940
         ctor:airwing.detach=0x100a293b0 ti_orders_group=0x103516d08 ctor:move.division=0x100b2dc30 act_ctor:move.division=0x100b2b440)
S2_120=(focus_can_start=0x1013f8530 army_ok=1 army_scan=0x4180420013800c0 army_max=0x2700268 army_vt=0x1034b0eb0 army_group_vt=0x10351b5e8 on:ability.trigger=1 type:ability.trigger=14513 on:occupation.state_law=1 type:occupation.state_law=15324 act_fill:diplomacy.lend_lease=0x1011e5490 diplo_accept_fn=0x100f8ddc0 diplo_accept_slot=0x228 on:exercise.set=1 type:exercise.set=13215 on:faction2.intel_slot=1 type:faction2.intel_slot=10500 on:faction2.program=1 type:faction2.program=12711 on:faction2.attach_scientist=1 type:faction2.attach_scientist=10513 f2_adv=0xd98400c10140070 f2_slots=0x700009001780408 f2_prog=0x69000081408 on:cfocus.set=1 type:cfocus.set=14048 on:cfocus.drop=1 type:cfocus.drop=14050 cf_got=0x10347ad30 cf_offs=0x303c1018 on:decrypt.start=1 type:decrypt.start=19064 on:decrypt.activate=1 type:decrypt.activate=19072 on:faction.goal=1 type:faction.goal=19604 on:faction.spymaster=1 type:faction.spymaster=19119 fg_got=0x10347aea8 fg_hash=0x303c4018040810 fg_list=0xd3002c00500050c fg_stride=0x440 on:promote.leader=1 type:promote.leader=13306 trait_got=0x10347aca8 trait_offs=0x5800640008 on:leader.learn_trait=1 type:leader.learn_trait=14525 mio_fns=0x101ed8bf0 train_can=0x1014876a0 ctor:construction.add=0x1001f9e80 build_ref_vt=0x1035341c0 ctor:politics.add=0x100206130 ctor:politics.replace=0x100209df0 ctor:research.start=0x100200640 ctor:holds.area_defense=0x10094a330 diplo_make_cmd=0x100f83c10 diplo_country_of=0x10127b0c0 diplo_date_vt=0x1035074c0 ctor:diplomacy.guarantee=0x100f9cf30 ctor:diplomacy.declare_war=0x100f8efb0 ctor:events.answer=0x1005ed6d0 events_vt_window=0x1035ead60 events_avail=0x1005f4d00 ctor:units.new_army=0x1009297b0 ctor:units.leader=0x100947af0 ctor:units.rename=0x100927290 ctor:units.army_group_new=0x10092aee0 ctor:units.to_army_group=0x10092c600 ctor:units.from_army_group=0x10092d120 orders_vt=0x1035173b8 orders_lookup=0x10095b520 ctor:orders.set_path=0x1009365b0 ctor:orders.new_front=0x100941c70 ctor:production2.add_line=0x1001ef670 ctor:airwing.merge=0x100a25a80 ctor:airwing.disband=0x100a28110 ctor:airwing.attach=0x100a29950
        ctor:airwing.detach=0x100a2a3c0 ti_orders_group=0x10351b6b0 ctor:move.division=0x100b2ed60 act_ctor:move.division=0x100b2c570)
# Seat blocks (CONVENTIONS.md, anchors): each seat adds ONLY directly under its own anchor line: its history comment,
# its S2N keys, its per-build keys and its stage-2 row count. S2_ON counts the rows that come on before the seats.
S2_ON=96  # F93: orders2.invasion_source
# ---- seat T
# (seat T, 10 Dec: raids.risk / raids.auto_launch / raids.auto_complete = the raid instance commands CSetRaidRiskLevelCommand,
#  CSetRaidAutoLaunchOption, CSetRaidAutoComplete (0x30: instance handle +0x24 / 0x4aef, one scalar +0x2c: 0x4afc / 0x286c
#  default 3 / 0x2888), read from the 1.20.1.0 serializers and "can do"; stage2_on 95 -> 98)
# (seat T, 10 Dec: the typed family: cohesion, line_convert, fleet_home, raid_priority, ground_crews, each read-back the
#  field its own execution stores (core/typed.c); stage2_on 98 -> 103)
S2_ON=$((S2_ON + 8))
S2N+=(on:raids.risk=1 on:raids.auto_launch=1 on:raids.auto_complete=1 type:raids.risk=16602 type:raids.auto_launch=19526 type:raids.auto_complete=19195 raids_ok=1 raids_inst=0x38004000340030 raids_prio=0x60 typed_rb:typed.cohesion=0x401a0 typed_rb:typed.line_convert=0x100ec crews=0x2b402a8 on:typed.cohesion=1 on:typed.line_convert=1 on:typed.fleet_home=1 on:typed.raid_priority=1 on:typed.ground_crews=1 type:typed.cohesion=12189 type:typed.line_convert=14301 type:typed.fleet_home=16738 type:typed.raid_priority=16737 type:typed.ground_crews=14785)
# ---- seat T3
# (seat T3, 10 Dec: typed_land.redeploy = CStrategicRedeploymentCommand (0x48: its unit action +0x28 with the division's
#  handle +0x34, the province +0x3c, flag +0x40, kind +0x44; the serializer read through its forwarding jump);
#  typed_land.railgun_order / railgun_assign = CRailwayGunManualOrderCommand / CAssignRailwayGunToOrdersGroup (0x48: the
#  guns +0x28 count +0x34, the province +0x40 / the army's handle +0x40; the assignment's serializer takes both as
#  arguments); the running abilities: the country's list +0x1318 / count +0x1324, entries 0x58 (from the trigger's
#  execution through its per-leader start); +3 rows)
S2_ON=$((S2_ON + 3))
S2N+=(on:typed_land.redeploy=1 type:typed_land.redeploy=13753 conf:typed_land.redeploy=0x7f
     on:typed_land.railgun_order=1 type:typed_land.railgun_order=19872 on:typed_land.railgun_assign=1 type:typed_land.railgun_assign=19870)
S2_1194+=(land_abilities=0x13241318 land_null=0x103717d20)  # the null tactic at the database - 8 as on 1.20
S2_120+=(land_abilities=0x13241318 land_null=0x10371cea0)
# (seat T3, 10 Dec: typed_land = CSetScorchedStateCommand (0x38: tag +0x24, the state by pointer +0x28, on +0x30),
#  CSetPreferredTacticCommand (0x30: tag +0x24 as 0x2a02, the tactic by pointer +0x28), CSetArmyLeaderPreferredTacticCommand
#  (0x38: leader +0x24, tactic +0x30); read-backs: the country's scorched list +0x1338/+0x1344, its tactic +0x1330, a
#  general's +0xed8, a tactic's name +0x10; the tactic database through the reader (1.19.4.1: not that shape, off);
#  stage2_on 103 -> 106)
S2_ON=$((S2_ON + 3))
S2N+=(on:typed_land.scorched=1 type:typed_land.scorched=19918 on:typed_land.tactic=1 type:typed_land.tactic=19911
     on:typed_land.leader_tactic=1 type:typed_land.leader_tactic=19927 land_offs=0x133813300ed80010)
S2_1194+=(land_ok=0x1111 land_db=0x103717d28)  # the reader at the auth slot + 0x18 (0xb0 on 1.19.4.1) resolves the tactic database here too
S2_120+=(land_ok=0x1111 land_db=0x10371cea8)
# ---- seat T2
# (seat T2, 10 Dec: the typed_navair family: engagement, underway, auto_reinforce (task forces), day_night, aggressiveness
#  (air wings); each read-back the field its own execution stores, directly, clamped or through the object's setter
#  (core/navair.c); stage2_on 103 -> 108; auto_home (fleets) 109; wing_priority 110; reserve (a fleet) 111)
S2_ON=$((S2_ON + 8))
S2N+=(on:typed_navair.engagement=1 type:typed_navair.engagement=13357 navair_rb:typed_navair.engagement=0x4038c on:typed_navair.underway=1 type:typed_navair.underway=16467 navair_rb:typed_navair.underway=0x10460 on:typed_navair.auto_reinforce=1 type:typed_navair.auto_reinforce=15170 navair_rb:typed_navair.auto_reinforce=0x104ef on:typed_navair.day_night=1 type:typed_navair.day_night=12246 navair_rb:typed_navair.day_night=0x100a0 on:typed_navair.aggressiveness=1 type:typed_navair.aggressiveness=13637 navair_rb:typed_navair.aggressiveness=0x400a4 on:typed_navair.auto_home=1 type:typed_navair.auto_home=10417 navair_rb:typed_navair.auto_home=0x100f4 on:typed_navair.wing_priority=1 type:typed_navair.wing_priority=12615 navair_rb:typed_navair.wing_priority=0x40024 on:typed_navair.reserve=1 type:typed_navair.reserve=15172)
# ---- end of the seat blocks
# ---- command rows: every G_SPEC row of the present family files (core/g_*.inc) is on, on every build checked here
for g in core/g_*.inc(N); do S2_ON=$((S2_ON + $(grep -c '^G_SPEC' $g))); done
S2_1194+=(stage2_on=$S2_ON)
S2_120+=(stage2_on=$S2_ON)
# bridge c9 F73 (10 Dec): the intelligence ledger's army-count getter, its intel level and tag-index helper (hand-found in
# the 1.20.1 disassembly: ledger 0x10209b080 -> 0x10023a400 -> 0x10127b7e0 x2, 0x100238820 kind 1; the same shape on all)
# naval dominance: the region tooltip's own functions (1.20.1 0x1025f14c0 calls own 0x1025f1ac0, enemy 0x1025f1bd0, the
# country record 0x1025f1380 before the "NAVAL_DOMINANCE_CURRENT_VALUE" formatter 0x1025ee9b0)
IN_1194=(intel_army=0x100239cc0 intel_level=0x1002380e0 intel_tag_index=0x1012782b0 dom_own=0x1025eea40 dom_enemy=0x1025eeb50 dom_lookup=0x1025ee300 sur_progress=0x10123c370 sur_limit=0x1012604b0)
IN_120=(intel_army=0x10023a400 intel_level=0x100238820 intel_tag_index=0x10127b7e0 dom_own=0x1025f1ac0 dom_enemy=0x1025f1bd0 dom_lookup=0x1025f1380 sur_progress=0x10123f8a0 sur_limit=0x1012639e0)
# the pause toggle's gate and the game's start step (core/clock.c): the toggle first asks a predicate on its idler member
# (1.20.2 +0x670 -> 0x102260960, hand-read) whose first test is the game state's "session started" byte +0x9b9 (set by
# 0x1006e91a0, which the start-game command's execute 0x100624060 reaches through the idler's start slot +0x2a8); the
# gate's global is the speed command's game-state global on every build
# the clock controls (core/clock.c): the idler's pause toggle (the virtual the pause key and the top bar call; in the
# disassembly 1.20.2 0x1007bf560, 1.20.3 0x1007c4170) with its pause byte, and the byte the hour clock checks before
# posting an hour (clock_fn per build below)
# the decisions read (core/decisions.c; 1.20.2 hand-read: the select-decision can-do 0x100217d30 calls the availability
# 0x1013b9280 ("is_available") and the status getter country+0xd48; FindInArray<CDecision> 0x1013cefc0 reads +0x28/+0x34;
# the status writer 0x1013c5cd0 tests +0x4c then saves the lists +0x58, +0x70; the cooldown writer 0x1013c07c0 key +0x108)
# the panel's filter (1.20.2 hand-read): the availability function is the decision's `available` trigger ("is_available"
# scope, decision +0x150) after its category's, NOT `allowed`; `allowed` is the country's status list +0x10 (getter
# 0x1013cc0a0) that the command's authorisation slot +0xa8 (0x100217ee0, "decision X is not allowed for TAG") and the panel
# (alert 0x1021161a0) walk; `visible` = "should_show" 0x1013b9470 (category +0xe0, decision +0x1f0) through the tag wrapper
# 0x1013b74a0. Builds before 1.20.2 have no such authorisation check (1.20.1 slot +0xa0 = the generic check only), so the
# list is not found there and the read refuses (dec_db=0): the panel route serves those builds.
DEC=(dec_arr=0x28 dec_status=0xd48 dec_taken=0x40 dec_list0=0x58 dec_list1=0x70 dec_key=0x108 dec_item=0x8 dec_cooldown=0x10)
CLK=(pause_slot=0x260 pause_byte=0x679 update_byte=0x480)
fail=0
if [[ -f "$V1203" || -f "$V9926" || -f "$V1202" ]]; then
  # 1.20.2.0: the code moved and one vtable slot was inserted before the authorisation slot (0xa0 -> 0xa8). Every
  # address below was checked against the 1.20.1 value by the binding ids pinned on both builds, aligned code
  # (scripts/macos_resolve.py), the vtable's class or the call sites (docs/HOI4_1_20_2_UPDATE.md)
  MOVED_1202=(0x1013f8530:0x1013fe0b0 0x1034b0eb0:0x1034b8f00 0x10351b5e8:0x1035240f0 0x1011e5490:0x1011eae20 0x100f8ddc0:0x100f93080 0x10347ad30:0x103482d30 0x10347aea8:0x103482ea8 0x10347aca8:0x103482ca8 0x101ed8bf0:0x101edeeb0 0x1014876a0:0x10148d290 0x1001f9e80:0x1001fb460 0x1035341c0:0x10353d028 0x100206130:0x100207710 0x100209df0:0x10020b8a0 0x100200640:0x100201c20 0x10094a330:0x10094d800 0x100f83c10:0x100f88ed0 0x10127b0c0:0x101280a90 0x1035074c0:0x10350fac0 0x100f9cf30:0x100fa21f0 0x100f8efb0:0x100f94270 0x1005ed6d0:0x1005f0c80 0x1035ead60:0x1035f3f00 0x1005f4d00:0x1005f82b0 0x1009297b0:0x10092cc80 0x100947af0:0x10094afc0 0x100927290:0x10092a760 0x10092aee0:0x10092e3b0 0x10092c600:0x10092fad0 0x10092d120:0x1009305f0 0x1035173b8:0x10351fce0 0x10095b520:0x10095e9f0 0x1009365b0:0x100939a80 0x100941c70:0x100945140 0x1001ef670:0x1001f0c50 0x100a25a80:0x100a28f10 0x100a28110:0x100a2b5a0 0x100a29950:0x100a2cde0 0x100a2a3c0:0x100a2d850 0x10351b6b0:0x1035241b8 0x100b2ed60:0x100b323f0 0x100b2c570:0x100b2fc00 0x10371cea8:0x1037260a8 0x10371cea0:0x1037260a0 0x10023a400:0x10023c2f0 0x100238820:0x10023a710 0x10127b7e0:0x1012811b0 0x1025f1ac0:0x1025f7fe0 0x1025f1bd0:0x1025f80f0 0x1025f1380:0x1025f78a0 0x10123f8a0:0x101245270 0x1012639e0:0x1012693b0)
  E1202=($S2_120 $IN_120)
  for p in $MOVED_1202; do E1202=(${E1202/%${p%%:*}/${p##*:}}); done  # each value ends its name=value element
  # 1.20.3.0 open beta: a new linker layout (classic external relocations, which the scan applies) and moved code; the
  # authorisation slot stays +0xa8. Every address below was checked against the 1.20.2 value by the binding ids pinned
  # on both builds, aligned code (scripts/macos_resolve.py, all 'high') or one whole-body match at a function start.
  # The pause gate's window members (+0x218, +0x180, +0x248) are as on 1.20.2: the gate predicate's twin
  # (scripts/macos_disp_match.py --func 0x102260960 -> 0x10226ff00, its only moved displacement idler +0x8c8 -> +0x8e0)
  MOVED_1203=(0x100a2b5a0:0x100a30e60 0x103723b88:0x103878788 0x1013fe0b0:0x101400400 0x1034b8f00:0x103601ab0 0x1035240f0:0x10366cbd8 0x1011eae20:0x1011ed170 0x100f93080:0x100f960b0 0x103482d30:0x1035d7528 0x103482ea8:0x1035d76a0 0x103482ca8:0x1035d74a0 0x101edeeb0:0x101eeeac0 0x10148d290:0x10148f560 0x1001fb460:0x1001fc950 0x10353d028:0x103685700 0x100207710:0x100208b60 0x10020b8a0:0x10020cc30 0x100201c20:0x1002030a0 0x10094d800:0x100953090 0x100f88ed0:0x100f8bf00 0x101280a90:0x101282dd0 0x10350fac0:0x1036585c0 0x100fa21f0:0x100fa5220 0x100f94270:0x100f972a0 0x1005f0c80:0x1005f1a10 0x1035f3f00:0x10373c970 0x1005f82b0:0x1005f9040 0x10092cc80:0x100932530 0x10094afc0:0x100950870 0x10092a760:0x100930010 0x10092e3b0:0x100933c60 0x10092fad0:0x100935380 0x1009305f0:0x100935ea0 0x10351fce0:0x1036687c8 0x10095e9f0:0x100964280 0x100939a80:0x10093f330 0x100945140:0x10094a9f0 0x1001f0c50:0x1001f21a0 0x100a28f10:0x100a2e7d0 0x100a2cde0:0x100a326a0 0x100a2d850:0x100a33110 0x1035241b8:0x10366cca0 0x100b323f0:0x100b37b40 0x100b2fc00:0x100b35350 0x1037260a8:0x10387ad68 0x1037260a0:0x10387ad60 0x10023c2f0:0x10023d530 0x10023a710:0x10023b950 0x1012811b0:0x1012834f0 0x1025f7fe0:0x102608180 0x1025f80f0:0x102608290 0x1025f78a0:0x102607a40 0x101245270:0x101247590 0x1012693b0:0x10126b6f0)
  E1203=($E1202)
  for p in $MOVED_1203; do E1203=(${E1203/%${p%%:*}/${p##*:}}); done
  E7728=( command_post=0x102866db0 queue_root=0x10388e070 queue_slot=0x90 research_factory=0x10022f3e0 \
    research_vtable=0x10360cf08 research_type_id=0x2f70 gamestate_vtable=0x103659aa0 idler_vtable=0x10365dfe0 fields=1 \
    auth_slot=0xa8 speed_type_id=0x2f42 speed_payload=0x24 speed_field=0x47c speed_range=5 speed_gs_global=0x10388e0f8 \
    forbid_desc=0x103878788 pause_slot=0x260 pause_byte=0x691 pause_table=0x691 update_byte=0x480 clock_fn=0x100706bf0 \
    start_byte=0x9b9 gate_holder=0x688 gate_fn=0x10226ff00 gate_gs_global=0x10388e0f8 start_step=0x100624df0 \
    gate_m0=0x218 gate_m1=0x180 gate_m2=0x248 \
    $S2 $S2N $E1203 $DEC dec_db=0x1038685b0 dec_available=0x1013bb5d0 dec_allowed=0x10 dec_visible=0x1013b97f0
    date_table=0x428 speed_table=0x47c player_table=0x4d8 tag_db=0x10387ad90 tag_stride=24
    country_index=0 countries=0 dec_timed=0 dec_instance=8 land_stride=0x58
    on:production.add_factories=1 type:production.add_factories=12149 on:production.remove_line=1
    type:production.remove_line=15235 on:air.transfer=1 type:air.transfer=12230 on:air.set_mission=1
    type:air.set_mission=12221 on:air.enable_mission=1 type:air.enable_mission=12222 type:diplomacy.guarantee=10545
    type:diplomacy.military_access=10545 type:diplomacy.offer_military_access=10545
    type:diplomacy.non_aggression=10545 type:diplomacy.improve_relations=10545 type:diplomacy.send_volunteers=10545
    type:diplomacy.recall_volunteers=10545 type:diplomacy.send_attache=10545 type:diplomacy.lend_lease=10545
    on:navyhq.admiral=1 type:navyhq.admiral=18857 on:plan.mode=1 type:plan.mode=13992 on:plan.clear=1
    type:plan.clear=13297 on:plan.motorization=1 type:plan.motorization=13571 on:plan.halt=1 type:plan.halt=10415
    on:division.disband=1 type:division.disband=12448 on:air.deploy=1 type:air.deploy=13091 on:navy.new_fleet=1
    type:navy.new_fleet=15158 on:template.delete=1 type:template.delete=13574 on:template.obsolete=1
    type:template.obsolete=19730 on:template.create=1 type:template.create=12197 on:template.edit=1
    type:template.edit=12198 on:design.obsolete=1 type:design.obsolete=13225 on:design.rename=1
    type:design.rename=12398 on:design.set_line=1 type:design.set_line=12142 on:intel.agency_create=1
    type:intel.agency_create=15670 on:intel.dismiss_operative=1 type:intel.dismiss_operative=15637 on:peace.pass=1
    type:peace.pass=12566 on:diplomacy2.air_base_access=1 type:diplomacy2.air_base_access=10545
    on:diplomacy2.offer_air_base_access=1 type:diplomacy2.offer_air_base_access=10545 on:diplomacy2.docking_rights=1
    type:diplomacy2.docking_rights=10545 on:diplomacy2.offer_docking_rights=1
    type:diplomacy2.offer_docking_rights=10545 on:diplomacy2.naval_blockade=1 type:diplomacy2.naval_blockade=10545
    type:diplomacy2.generate_war_goal=10545 on:diplomacy2.peace_proposal=1 type:diplomacy2.peace_proposal=10545
    type:diplomacy2.call_ally=10545 type:diplomacy2.join_ally=10545 type:diplomacy2.send_expeditionary_force=10545
    on:diplomacy2.return_all_expeditionary_forces=1 type:diplomacy2.return_all_expeditionary_forces=10545
    on:diplomacy2.reduce_autonomy=1 type:diplomacy2.reduce_autonomy=10545 on:diplomacy2.increase_autonomy=1
    type:diplomacy2.increase_autonomy=10545 on:diplomacy2.request_access_to_license_production=1
    type:diplomacy2.request_access_to_license_production=10545 type:diplomacy2.request_licensed_production=10545
    on:diplomacy2.cancel_licensed_production=1 type:diplomacy2.cancel_licensed_production=10545
    type:diplomacy2.embargo=10545
  )
fi
if [[ -f "$V1203" ]]; then
  echo "== 1.20.3.0 e297 (7728)"
  ${SCAN_BUILD_DIR:-./build}/scan_file "$V1203" $E7728 | grep -E "^expect|resolved" || fail=1
  [ ${pipestatus[1]} = 0 ] || fail=1
fi
if [[ -f "$V9926" ]]; then
  # The optimized build inlines tag lookup and uses a scalar date. Override by
  # fact name: equal 7728 values need not have equal replacements on 9926.
  typeset -A expected
  for entry in $E7728; do expected[${entry%%=*}]=${entry#*=}; done
  changes=(
    command_post=0x1038f4570 queue_root=0x10472ab00 research_factory=0x1006683b0 research_vtable=0x1044b7648
    gamestate_vtable=0x104504eb0 idler_vtable=0x104509358 speed_field=0x410 speed_gs_global=0x10472abd0
    forbid_desc=0x10470b9c8 update_byte=0x414 clock_fn=0x100f37eb0 start_byte=0x949 gate_fn=0x1032423c0
    gate_gs_global=0x10472abd0 start_step=0x100df27a0 gate_m0=0x180 gate_m1=0x218 player_tag=0x468 regions_arr=0x268
    regions_cnt=0x274 order_id_off=0x1ec order_provs_off=0x48 order_divs_off=0x1b8 order_children_off=0x1a0
    root_front_off=0x200 root_range_off=0x210 unit_theatre_off=0x258 focus_offs=0x13010d810e80188
    focus_cap=0x52c0d1002cc win_flag_off=0xfe0 pend_arr_off=0x4a8 diplo_date_off=0x3dc diplo_act_date_off=0x24
    wg_holder_off=0xd10 wg_list_off=0x60 wg_count_off=0x6c wg_target_off=0x24 act_size:diplomacy.guarantee=0x48
    act_size:diplomacy.declare_war=0x50 act_goal_off:diplomacy.declare_war=0x44
    act_units:diplomacy.send_volunteers=0x486802 act_units:diplomacy.recall_volunteers=0x486804
    act_size:diplomacy.lend_lease=0x118 act_pools:diplomacy.lend_lease=0x58009800d8
    act_goal_off:diplomacy2.generate_war_goal=0x60 act_units:diplomacy2.generate_war_goal=0x480000
    act_units:diplomacy2.send_expeditionary_force=0x480000 act_units:diplomacy2.request_licensed_production=0x480000
    act_goal_off:diplomacy2.request_licensed_production=0x60 act_offs:diplomacy2.request_licensed_production=0x78
    act_units:diplomacy2.call_ally=0x480000 act_units:diplomacy2.join_ally=0x480000 holds_area_off=0xb8
    holds_area_cnt=0xc4 holds_setting_off=0xd0 train_offs=0xcf80018 mio_list=0xcf00130013c crews=0x2740268
    land_offs=0x131813100eb00010 navair_rb:typed_navair.engagement=0x4034c navair_rb:typed_navair.underway=0x10420
    navair_rb:typed_navair.auto_reinforce=0x104af focus_can_start=0x1020ca9d0 army_scan=0x3d803e0013800c0
    army_vt=0x1044abde0 army_group_vt=0x104517f00 act_fill:diplomacy.lend_lease=0x101de1a40
    diplo_accept_fn=0x101ab4770 f2_adv=0xd78400c10140070 f2_slots=0x6b8009001600408 f2_prog=0x64800081408
    cf_got=0x10448a650 fg_got=0x10448a7c8 fg_list=0xd1002b804f004fc fg_stride=0x430 trait_got=0x10448a5c8
    mio_fns=0x102e6b080 train_can=0x10218bf20 ctor:construction.add=0x10061c860 build_ref_vt=0x104531248
    ctor:politics.add=0x10062d890 ctor:politics.replace=0x100633440 ctor:research.start=0x100626280
    ctor:holds.area_defense=0x101229900 diplo_make_cmd=0x101aa8a00 diplo_country_of=0x0 diplo_date_vt=0x0
    ctor:diplomacy.guarantee=0x101acaed0 ctor:diplomacy.declare_war=0x101ab5de0 ctor:events.answer=0x100db0cd0
    events_vt_window=0x1045e46b0 events_avail=0x102696aa0 ctor:units.new_army=0x1011fea60
    ctor:units.leader=0x101225d80 ctor:units.rename=0x1011fc330 ctor:units.army_group_new=0x101200700
    ctor:units.to_army_group=0x101202610 ctor:units.from_army_group=0x1012033b0 orders_vt=0x104513928
    orders_lookup=0x10123da60 ctor:orders.set_path=0x10120e7c0 ctor:orders.new_front=0x10121e580
    ctor:production2.add_line=0x10060eae0 ctor:airwing.merge=0x10134c2c0 ctor:airwing.disband=0x10134f5b0
    ctor:airwing.attach=0x101351480 ctor:airwing.detach=0x101352340 ti_orders_group=0x1045182f0
    ctor:move.division=0x1014973a0 act_ctor:move.division=0x1014939c0 land_abilities=0x130412f8 land_null=0x104722558
    land_db=0x104722560 intel_army=0x100678e20 intel_level=0x100675540 intel_tag_index=0x10472bce8 dom_own=0x10362f580
    dom_enemy=0x10362f7c0 dom_lookup=0x10472bce8 sur_progress=0x101e5b2d0 sur_limit=0x101e98550 dec_status=0xd28
    dec_db=0x1046e1f40 dec_available=0x102063860 dec_visible=0x102061140
    date_table=0x3dc speed_table=0x410 player_table=0x468 tag_db=0x1047225a0
    country_index=0x10472bce8 countries=0x10472bce0 dec_timed=0xa0 dec_instance=0x10 land_stride=0x48
    crews_fn=0x101e4af90
  )
  for entry in $changes; do expected[${entry%%=*}]=${entry#*=}; done
  E9926=()
  for name in ${(ok)expected}; do E9926+=("$name=$expected[$name]"); done
  echo "== 1.20.3.0 bb4c (9926)"
  ${SCAN_BUILD_DIR:-./build}/scan_file "$V9926" $E9926 | grep -E "^expect|resolved" || fail=1
  [ ${pipestatus[1]} = 0 ] || fail=1
fi
if [[ $1 == --beta ]]; then exit $fail; fi
echo "== 1.19.4.1 f584 ($NEW)"
./build/scan_file $NEW command_post=0x10284d4a0 queue_root=0x10372afc0 queue_slot=0x90 \
  research_factory=0x10022bb70 research_vtable=0x1034b7fa8 research_type_id=0x2f70 \
  gamestate_vtable=0x1035044e8 idler_vtable=0x1035089d8 fields=1 $CLK $S1 $S2 $S2N $S2_1194 $IN_1194 dec_db=0 dec_allowed=0 dec_visible=0 | grep -E "^expect|resolved" || fail=1
[ ${pipestatus[1]} = 0 ] || fail=1
echo "== 1.19.3 c01a ($OLD): same scans, different addresses; no field table (reads off by design)"
./build/scan_file $OLD command_post=0x1026d57a0 queue_root=0x1035196c0 queue_slot=0x90 \
  research_factory=0x100218c50 research_vtable=0x1032ba448 research_type_id=0x2f70 \
  gamestate_vtable=0x103306260 idler_vtable=0x103308f90 fields=0 auth_slot=0 speed_type_id=0 forbid_desc=0x103505990 stage2_on=0 pause_slot=0x258 pause_byte=0x679 update_byte=0 \
  intel_army=0x100226a40 intel_level=0x100224e60 intel_tag_index=0x1011d76d0 dom_own=0x102477030 dom_enemy=0x102477140 dom_lookup=0x1024768f0 sur_progress=0x10119ba30 sur_limit=0x1011bf800 | grep -E "^expect|resolved" || fail=1
[ ${pipestatus[1]} = 0 ] || fail=1
echo "   (1.19.3's Post has no authorisation step: post_layout and speed_command stay OFF there, by design)"
if [ -f "$V120" ]; then
  echo "== 1.20.0.0 macOS ($V120): every scan incl. stage 1 resolves; the field table (fields unchanged, tag array root moved)"
  ./build/scan_file $V120 command_post=0x1028505d0 queue_root=0x103730150 queue_slot=0x90 research_factory=0x10022c2b0 \
    research_vtable=0x1034bc180 research_type_id=0x2f70 gamestate_vtable=0x103508988 idler_vtable=0x10350cea0 fields=1 \
    auth_slot=0xa0 speed_type_id=0x2f42 speed_payload=0x24 speed_field=0x47c speed_range=5 speed_gs_global=0x1037301d0 \
    forbid_desc=0x10371a988 $CLK clock_fn=0x1006fe6e0 $S2 $S2N $S2_120 $IN_120 dec_db=0 dec_allowed=0 dec_visible=0 | grep -E "^expect|resolved" || fail=1
  [ ${pipestatus[1]} = 0 ] || fail=1
fi
if [ -f "$V1201" ]; then
  echo "== 1.20.1.0 macOS ($V1201): the 1.20.0.0 expectations (the command code is at the same addresses)"
  ./build/scan_file $V1201 command_post=0x1028505d0 queue_root=0x103730150 queue_slot=0x90 research_factory=0x10022c2b0 \
    research_vtable=0x1034bc180 research_type_id=0x2f70 gamestate_vtable=0x103508988 idler_vtable=0x10350cea0 fields=1 \
    auth_slot=0xa0 speed_type_id=0x2f42 speed_payload=0x24 speed_field=0x47c speed_range=5 speed_gs_global=0x1037301d0 \
    forbid_desc=0x10371a988 $CLK clock_fn=0x1006fe6e0 $S2 $S2N $S2_120 $IN_120 dec_db=0 dec_allowed=0 dec_visible=0 | grep -E "^expect|resolved" || fail=1
  [ ${pipestatus[1]} = 0 ] || fail=1
fi

if [ -f "$V1202" ]; then
  echo "== 1.20.2.0 macOS ($V1202): every scan, the moved addresses, the auth slot +0xa8"
  ./build/scan_file $V1202 command_post=0x1028571b0 queue_root=0x1037393c0 queue_slot=0x90 research_factory=0x10022e1a0 \
    research_vtable=0x1034c4358 research_type_id=0x2f70 gamestate_vtable=0x103510f88 idler_vtable=0x1035154c8 fields=1 \
    auth_slot=0xa8 speed_type_id=0x2f42 speed_payload=0x24 speed_field=0x47c speed_range=5 speed_gs_global=0x103739440 \
    forbid_desc=0x103723b88 $CLK clock_fn=0x100701d10 start_byte=0x9b9 gate_holder=0x670 gate_fn=0x102260960 \
    gate_gs_global=0x103739440 start_step=0x100624060 gate_m0=0x218 gate_m1=0x180 gate_m2=0x248 \
    $S2 $S2N $E1202 $DEC dec_db=0x103714bf0 dec_available=0x1013b9280 dec_allowed=0x10 dec_visible=0x1013b74a0 | grep -E "^expect|resolved" || fail=1
  [ ${pipestatus[1]} = 0 ] || fail=1
fi


echo "== battle-plan order reader (engineer 73) on a structure laid out with each build's scanned facts"
./build/orders_test $NEW | grep -E "FAIL|ALL PASS" || fail=1
echo "== NewFront's line builder and the parent fields it reads, pinned per build (offensives under an army group)"
for X in "$NEW=0x100902bd0" "$V120=0x100903be0" "$V1201=0x100903be0" "$V1202=0x1009070b0" "$V1203=0x10090c940"; do
  E=${X%%=*}; [ -n "$E" ] && [ -f "$E" ] || continue
  got=$(./build/scan_file $E 2>/dev/null | grep -o '"line_builder":"[^}]*')
  want="\"line_builder\":\"${X##*=}\",\"own_line\":616,\"parts\":617,\"parts_list\":624,\"part_of\":620"
  [ "$got" = "$want" ] && echo "line builder ${X##*=}: ok" || { echo "FAIL line builder on $E: $got"; fail=1; }
done
echo "== no store into game memory but the one named exception (review 1210 S2-5, docs/dev/BRIDGE_WRITE_EXCEPTION.md)"
python3 tools/no_game_writes.py macos core || fail=1
python3 tools/hello_fields.py || fail=1
# F92: the field-built families reach their rule in the post; every seat hello block writes at the end of the text
python3 tools/post_rules.py | grep -E "FAIL|POST RULES" || fail=1
[ ${pipestatus[1]} = 0 ] || fail=1
if [ -f "$V120" ]; then ./build/orders_test $V120 | grep -E "FAIL|ALL PASS" || fail=1; [ ${pipestatus[1]} = 0 ] || fail=1; fi
echo "== the own armies reader and its change tracker (bridge c9 slice 4) on a synthetic image"
./build/armies_test | grep -E "FAIL|ALL PASS" || fail=1
[ ${pipestatus[1]} = 0 ] || fail=1
./build/capture_test | grep -E "FAIL|bench|ALL PASS" || fail=1; [ ${pipestatus[1]} = 0 ] || fail=1 # c10 seat H: the coherent image capture
echo "== the national focus readers (bridge c9 slice 2) on a synthetic image laid out with the scanned facts"
./build/focus_test | grep -E "FAIL|ALL PASS" || fail=1
[ ${pipestatus[1]} = 0 ] || fail=1
echo "== the typed_land read-back finders (seat T3) on synthetic code"
./build/landspec_test | grep -E "FAIL|LANDSPEC ALL PASS" || fail=1
[ ${pipestatus[1]} = 0 ] || fail=1
echo "== the organisations reader (engineer 84) on a synthetic image laid out with the scanned facts"
./build/mio_test | grep -E "FAIL|ALL PASS" || fail=1
[ ${pipestatus[1]} = 0 ] || fail=1
echo "== the own raid reader (seat T) on a synthetic image laid out with the scanned facts"
./build/raids_test | grep -E "FAIL|ALL PASS"; [ ${pipestatus[1]} = 0 ] || fail=1
./build/typed_test | grep -E "FAIL|ALL PASS"; [ ${pipestatus[1]} = 0 ] || fail=1
./build/navair_test | grep -E "FAIL|ALL PASS"; [ ${pipestatus[1]} = 0 ] || fail=1 # seat T2

echo "== 1.19.4.1 through the PROCESS view (segments laid out at a nonzero slide, as dyld maps them)"
SCAN_AS_PROCESS=1 ./build/scan_file $NEW command_post=0x10284d4a0 queue_root=0x10372afc0 queue_slot=0x90 \
  research_factory=0x10022bb70 research_vtable=0x1034b7fa8 research_type_id=0x2f70 \
  gamestate_vtable=0x1035044e8 idler_vtable=0x1035089d8 fields=1 $CLK $S1 $S2 $S2N $S2_1194 2>&1 | grep -E "^expect|resolved|process view" || fail=1
[ ${pipestatus[1]} = 0 ] || fail=1

echo "== load test: stand-in host, not the game"
T=$(mktemp -d); mkdir -p $T/Fake.app/Contents/MacOS; cp build/fake_host $T/Fake.app/Contents/MacOS/hoi4
HOI4_INPROC_LOG=$T/inproc.log HOI4_INPROC_DELAY_S=1 HOI4_INPROC_POST=set_game_speed HOI4_INPROC_SOCK=$T/s.sock DYLD_INSERT_LIBRARIES=$PWD/build/libhoi4live_inproc.dylib \
  $T/Fake.app/Contents/MacOS/hoi4 4 > $T/host.out; rc=$?
cat $T/host.out; cat $T/inproc.log
grep -q '"dyld_insert_libraries_after_load":null' $T/host.out || { echo "FAIL: environment not cleaned"; fail=1; }
grep -q '"stage1_switches_after_load":null' $T/host.out || { echo "FAIL: stage-1 switches left in the environment"; fail=1; }
[ -e $T/s.sock ] && { echo "FAIL: channel opened in a non-game image"; fail=1; }
grep -q '"event":"loaded"' $T/inproc.log || { echo "FAIL: module did not load"; fail=1; }
grep -q '"event":"inert"' $T/inproc.log || { echo "FAIL: module did not go inert on a non-game image"; fail=1; }
[ $rc = 0 ] || { echo "FAIL: host exit $rc"; fail=1; }
echo "== load test: another program name (module must stay silent)"
cp build/fake_host $T/other; HOI4_INPROC_LOG=$T/other.log DYLD_INSERT_LIBRARIES=$PWD/build/libhoi4live_inproc.dylib $T/other 0 >/dev/null
[ -e $T/other.log ] && { echo "FAIL: module acted in a non-game process"; fail=1; } || echo "silent: ok"
rm -rf $T
echo "== the module's own build gate (bridge c9): a wrong identity refuses every post even when the scans resolve"
for X in "$V1201" "$V120" "$NEW"; do [ -f "$X" ] && { ./build/gate_test "$X" | grep -E "FAIL|GATE ALL PASS|GATE FAILED" || fail=1; [ ${pipestatus[1]} = 0 ] || fail=1; break; }; done
./build/gate_test | grep -E "FAIL|GATE ALL PASS|GATE FAILED" || fail=1
[ ${pipestatus[1]} = 0 ] || fail=1
# ---- command rows
echo "== the command-row argument rules (core/gcmds.c)"
./build/gcmd_test | grep -E "FAIL|GRANGE" || fail=1
[ ${pipestatus[1]} = 0 ] || fail=1
# ---- test-bed save load
echo "== the test-bed save load (core/testload.c): the game's own in-session load found on every build checked here"
TL=()
[ -f "$NEW" ] && TL+=("$NEW=0x1006ce2f0")
[ -n "$V120" ] && [ -f "$V120" ] && TL+=("$V120=0x1006cee90")
[ -n "$V1201" ] && [ -f "$V1201" ] && TL+=("$V1201=0x1006cee90")
[ -n "$V1202" ] && [ -f "$V1202" ] && TL+=("$V1202=0x1006d24c0")
[ -n "$V1203" ] && [ -f "$V1203" ] && TL+=("$V1203=0x1006d73a0")
./build/testload_test $TL | grep -E "FAIL|TESTLOAD" || fail=1
[ ${pipestatus[1]} = 0 ] || fail=1
# ---- order readiness
echo "== the order readiness check (core/oready.c): the game's own check found on every build checked here"
OR=()
[ -f "$NEW" ] && OR+=("$NEW=0x1008fbc30")
[ -n "$V120" ] && [ -f "$V120" ] && OR+=("$V120=0x1008fcc40")
[ -n "$V1201" ] && [ -f "$V1201" ] && OR+=("$V1201=0x1008fcc40")
[ -n "$V1202" ] && [ -f "$V1202" ] && OR+=("$V1202=0x100900110")
[ -n "$V1203" ] && [ -f "$V1203" ] && OR+=("$V1203=0x1009059a0")
./build/oready_test $OR | grep -E "FAIL|OREADY" || fail=1
[ ${pipestatus[1]} = 0 ] || fail=1
echo "== the channel and the posting policy against a mock game (stage 1)"
python3 -I tools/ipc_test.py build | grep -E "FAIL|ALL PASS|FAILED" || fail=1
[ ${pipestatus[1]} = 0 ] || fail=1
echo "== the hourly reads in one main-thread job (core/mainjob.c), against a stand-in main thread"
./build/mainjob_test | grep -E "FAIL|MAINJOB|serial" || fail=1
[ ${pipestatus[1]} = 0 ] || fail=1
echo "== main-thread queue inside an SDL-style Cocoa event pump (the route the module uses to reach the UI's thread)"
./build/pump_host || fail=1
[ $fail = 0 ] && echo "ALL PASS" || echo "FAILED"
exit $fail
