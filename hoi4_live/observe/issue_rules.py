"""What each kind of issue means: its class, the executor lane that owns it, how long it may stay
open (a value judgement with its reason) and, for judgement calls, the named alternatives.

Classes (the owner's five): technical, tool_use, duplicate, idling, gameplay.

Deadlines are game days counted from the first sighting. Each one is a statement of what the
open issue costs per day, never a bare threshold: an idle research slot loses a day of research
every day and the research lane is checked every tick, so one day is already late; a losing
exchange needs two weeks of reads to be a trend and not one bad battle.
"""
from __future__ import annotations

CLASSES = ("technical", "tool_use", "duplicate", "idling", "gameplay")

# code -> (class, lane, days at war, days at peace, why this deadline)
RULES = {
    # --- idling: something assignable left unassigned ---------------------------------------
    "research_slot_idle": ("idling", "research", 1, 1,
                           "an idle slot loses a day of research each day and the research lane is offered every tick"),
    "military_factories_unassigned": ("idling", "production", 2, 3,
                                      "a factory on no line produces nothing, and a line started later "
                                      "starts again from low efficiency"),
    "free_military_factories": ("idling", "production", 2, 3,
                                "a factory on no line produces nothing; the production lane gets a turn every pass"),
    "civilian_factories_idle": ("idling", "construction", 3, 3,
                                "an idle civilian factory builds nothing; a project queued takes it the next day"),
    "free_civilian_factories": ("idling", "construction", 3, 3,
                                "an idle civilian factory builds nothing; a project queued takes it the next day"),
    "dockyards_unassigned": ("idling", "dockyards", 7, 7,
                             "an idle dockyard builds no convoy or ship; one week covers a hull's research wait"),
    "free_dockyards": ("idling", "dockyards", 7, 7,
                       "an idle dockyard builds no convoy or ship; one week covers a hull's research wait"),
    "army_group_without_field_marshal": ("idling", "command", 3, 7,
                                         "the group's armies lose the marshal's skills and he gains no experience; "
                                         "assigning one is a single order"),
    "army_without_general": ("idling", "command", 3, 7,
                             "an army without a general gets no skills and levels no one"),
    "command_power_at_cap": ("idling", "seams", 7, 14,
                             "command power at its cap is lost every day it is not spent; hoi4_army_abilities "
                             "names the ability worth it in each army's situation (staff_office_plan before an "
                             "attack, rotating_reserves while reinforcing, makeshift_bridges at a river)"),
    "political_power_unspent": ("idling", "politics", 14, 30,
                                "banked power with an affordable pick buys nothing; a month covers saving for a "
                                "costlier one"),
    "decisions_available": ("idling", "decisions", 14, 30,
                            "a decision the plan does not decide is the model's choice; a month is long for it"),
    "doctrine_affordable": ("idling", "extras", 7, 14,
                            "experience banked with a doctrine affordable gives nothing until it is spent"),
    "doctrines_available": ("idling", "extras", 7, 14,
                            "experience banked with a doctrine affordable gives nothing until it is spent"),
    "special_project_idle": ("idling", "extras", 14, 14,
                             "a facility without a project wastes its scientists' days"),
    "special_project_available": ("idling", "extras", 14, 14,
                                  "a facility without a project wastes its scientists' days"),
    "scientist_unassigned": ("idling", "extras", 14, 14, "a free scientist advances no project"),
    "mio_traits": ("idling", "mio_traits", 21, 21,
                   "a design company's trait points give nothing until picked; its lane may wait for an attack, "
                   "not for three weeks"),
    "modify_officer_corps": ("idling", "officer_corps", 30, 30, "an empty spirit slot gives no bonus"),
    "air_wings_without_mission": ("idling", "air_plan", 2, 14,
                                  "planes on the ground do nothing; at war each day without a mission is a day "
                                  "the enemy owns the air"),
    "naval_task_force_idle": ("idling", "navy", 14, 30, "a fleet on hold raids and protects nothing"),
    "admiral_assignable": ("idling", "navy", 14, 30, "a fleet without an admiral fights without his skills"),
    "army_without_order": ("idling", "war", 1, 30,
                           "at war an army without an order fights only where each division wanders"),
    "front_without_divisions": ("idling", "war", 2, 14, "a front with no divisions holds nothing"),
    "divisions_unassigned": ("idling", "war", 3, 30, "divisions in no army take no orders"),
    "war_orders_silent": ("idling", "war", 3, 3,
                          "an executing operation that sends no army order for days is not steering its war"),
    "intel_no_network_abroad": ("idling", "intelligence", 30, 60,
                                "no operation can start without a network abroad"),
    "outdated_equipment_in_production": ("idling", "designs", 30, 60,
                                         "old equipment produced while a newer design exists"),
    "missing_equipment_production": ("idling", "production", 14, 30, "equipment the army needs has no line"),
    # --- sinks and slots (sinks.py and the server's derived omission rows; engineer 66) --------
    "experience_unspent": ("idling", "officer_corps", 14, 30,
                           "experience buys nothing until spent and every day at the pool's cap (defines "
                           "MAX_*_EXPERIENCE) is lost; two weeks at war cover saving for a costlier named spend"),
    "doctrine_track_complete": ("idling", "extras", 30, 60,
                                "a track past its last reward reserves only a quarter of its mastery up to a "
                                "cap; a month is long enough to choose its next subdoctrine"),
    "doctrine_track_no_mastery": ("gameplay", "extras", 60, 90,
                                  "a subdoctrine whose arm never fights gives nothing; two months show the arm "
                                  "is not coming"),
    "manpower_idle": ("gameplay", "training", 30, 60,
                      "men no row trains add nothing; a month covers a training row's wait for its stock"),
    "manpower_surplus": ("gameplay", "training", 30, 60,
                         "men no row trains add nothing; a month covers a training row's wait for its stock"),
    "fleet_training_at_war": ("idling", "navy", 3, 3,
                              "at war a task force on exercise raids, patrols and escorts nothing; ordering "
                              "the war mission is one call once its region is held"),
    "reserve_fleet_ships": ("idling", "navy", 14, 30,
                            "ships in a reserve fleet have no admiral and no mission"),
    "operatives_home_only": ("idling", "intelligence", 30, 60,
                             "operatives at home build no network abroad; a month covers a network's start"),
    "decryption_unread": ("technical", "intelligence", 30, 30,
                          "cipher progress per enemy is not read: decryption cannot be judged"),
    "decryption_idle": ("idling", "intelligence", 7, 30,
                        "at war a cipher left unbroken gives the enemy its full intelligence"),
    "mio_state_unread": ("technical", "mio_traits", 7, 7,
                         "MIO orders that cannot be read back are re-sent blind; the read is the cause"),
    "special_project_kind_without_facility": ("gameplay", "extras", 90, 90,
                                              "a project kind with no facility is a plan judgement (a facility's "
                                              "cost against the project); a quarter is long for an unsaid one"),
    "conscription_above_need": ("gameplay", "politics", 30, 60,
                                "a law's penalties paid for men nobody trains; a month covers the training rows' "
                                "catch-up"),
    "lane_due_idle": ("idling", None, 0, 0,
                      "the executor names it only after a month with plan rows due and no order of the rule "
                      "taken by the game (the slowest rule cadence), with the rule's own cause: it is late on "
                      "sight"),
    "lane_wait_outlived": ("idling", None, 0, 0,
                           "the owning rule has said the same thing past the row's own deadline: the wait "
                           "outlived its reason"),
    "lane_silent": ("technical", None, 0, 0,
                    "a rule past the row's deadline that neither acts nor states why is a fault of the rule: "
                    "the gate counts it"),
    "officer_corps_slot_empty": ("idling", "officer_corps", 14, 30, "an empty spirit slot gives no bonus"),
    "weak_formation_fielded": ("gameplay", "formations", 30, 60,
                               "a weak formation takes width, supply and a place in an army; a month covers "
                               "converting it"),
    "armour_gap": ("gameplay", "formations", 7, 14,
                   "rifles against tanks: our piercing below the armour our battles showed (or theirs through our "
                   "tanks) loses damage every hour of every battle; a week at war covers adding the company or "
                   "starting the gun"),
    "plan_row_no_line": ("gameplay", "production", 7, 14,
                         "a dated production row with no line builds nothing toward the date it serves; the "
                         "balance acts every pass, so a week at war and two in peace covers a design or a "
                         "refusal (bu161: fighter and CAS rows read as unmet for a year)"),
    "train_line_missing": ("gameplay", "logistics", 30, 60,
                           "the start trains cover only the start network; fronts and strikes eat them"),
    "trains_falling": ("gameplay", "logistics", 14, 30, "short trains cut supply up to half"),
    "starving_hubs_low": ("gameplay", "war", 7, 14,
                          "an army under its supply floor with hubs not motorised loses strength daily"),
    "special_project_facility_idle": ("idling", "extras", 7, 14,
                                      "a facility without a project wastes its scientist's days"),
    "no_national_focus": ("idling", "focus", 1, 1, "a day without a focus is a day of focus lost"),
    "import_above_need": ("idling", "trade", 7, 14,
                          "a civilian factory paid for imports above the lines' need builds nothing; the trade "
                          "lane re-judges when a line or a state changes, so a week at war and two in peace "
                          "cover its period (w163b: 24 steel bought in 1936 still came in at 1940, 227 over need)"),
    "division_no_equipment": ("gameplay", "production", 7, 14,
                              "divisions under strength fight below their numbers; the short line is raised by need"),
    "few_manpower": ("gameplay", "training", 14, 30,
                     "a low pool stops reinforcement and training; the law's date is the plan's computed choice"),
    "air_reserve_unused": ("idling", "air_plan", 7, 14,
                           "planes in the stockpile fly nothing; the air plan's deploy forms or reinforces wings"),
    "no_crypto_is_being_decrypted": ("idling", "intelligence", 14, 30,
                                     "a cipher not worked on gives no decryption bonus at the war"),
    "unassigned_divisions": ("idling", "war", 3, 30, "divisions in no army take no orders"),
    # --- gameplay ---------------------------------------------------------------------------
    "province_overstacked": ("gameplay", "war", 3, 14,
                             "divisions beyond what the province supplies lose organisation and strength daily"),
    "losing_exchange": ("gameplay", "war", 14, 14,
                        "two weeks of reads make a trend rather than one bad battle; a war paid at a losing "
                        "ratio for longer is lost"),
    "victory_points_flat": ("gameplay", "war", 21, 21,
                            "three weeks of fighting without a point taken means the attack is stalled"),
    "war_losing": ("gameplay", "war", 3, 3,
                   "a war whose value is below 0 loses ground, men or time every day; three days of reads separate a "
                   "trend from one bad battle and leave the answer time before more is lost"),
    "own_state_enemy_held": ("gameplay", "war", 7, 7,
                             "an own state held by the enemy costs its factories and points; a week allows a "
                             "counterattack to start"),
    "threatened_state_undefended": ("gameplay", "war", 2, 7, "a state on a hostile border with no division falls"),
    "default_overcommitted": ("gameplay", "war", 1, 2,
                              "one army named the default answer for several states carries out one of them (an "
                              "army holds one commitment): every other state falls back to no order at the deadline"),
    "offensive_at_own_state": ("gameplay", "war", 2, 7, "an arrow at our own state attacks nothing"),
    "offensive_off_line": ("gameplay", "war", 7, 14, "an arrow that does not start from its front line"),
    "planning_near_zero": ("gameplay", "war", 3, 14,
                           "an attack without planning bonus fights at a disadvantage it need not take"),
    "planning_low_at_declaration": ("gameplay", "gate", 0, 0,
                                    "the declaration came before the attacking armies had planned: the first "
                                    "battles are fought without the bonus"),
    "order_not_executing": ("gameplay", "war", 7, 30, "a battle plan that never executes"),
    "arrow_not_executing": ("gameplay", "war", 1, 3,
                            "divisions on an arrow that does not execute stand still; a day is the bar for "
                            "the operation's repair (stop and execute)"),
    "army_outside_group_front": ("gameplay", "war", 1, 3,
                                 "an army with its own order inside a group takes no part in the group's front; "
                                 "a day is the bar for the operation to clear it"),
    "air_away_from_front": ("gameplay", "air_plan", 3, 14,
                            "planes flying land missions where no front of ours lies do not help the war"),
    "supply_collapsing": ("gameplay", "war", 7, 14,
                          "supply falling on an attacking front stops the attack before the enemy does"),
    "checkpoint_missed": ("gameplay", "gate", 0, 0,
                          "the plan's dated checkpoint is past and not met: the plan's later steps assume it"),
    "doctrine_done_not_held": ("tool_use", "extras", 0, 0,
                               "the executor will never adopt a doctrine it counts done; every day banks the "
                               "experience the plan meant for it"),
    "force_behind_plan": ("gameplay", "training", 30, 30,
                          "the operations were sized on the plan's forecast; a month short is a training or "
                          "production gap, not noise"),
    "equipment_short": ("gameplay", "production", 7, 14, "divisions short of equipment fight weaker"),
    "equipment_depleting": ("gameplay", "production", 14, 30, "the stockpile runs out at this rate"),
    "resource_deficit": ("gameplay", "trade", 30, 30, "lines short of resources run below efficiency"),
    "insufficient_resources": ("gameplay", "trade", 30, 30, "lines short of resources run below efficiency"),
    "unfulfilled_import_requests": ("gameplay", "trade", 30, 30, "an import request nobody fills"),
    "convoys_short": ("gameplay", "convoys", 14, 30, "trade and supply by sea stop without convoys"),
    "resistance_above_target": ("gameplay", "occupation", 30, 30, "resistance above target grows into revolt"),
    "battle_reserve_waiting": ("gameplay", "war", 3, 3,
                               "divisions in reserve behind a full combat width fight nobody; spread them"),
    "battle_across_river": ("gameplay", "war", 3, 3, "an attack across a river fights at a penalty"),
    "battle_being_lost": ("gameplay", "war", 3, 3, "a battle being lost costs men and ground"),
    "battle_low_organisation": ("gameplay", "war", 3, 3, "attackers at low organisation lose the battle"),
    "war_day_without_turn": ("idling", "war", 0, 1,
                             "a game day at war with no war turn is a day the war was not managed"),
    "attacking_exhausted": ("gameplay", "war", 1, 3,
                            "worn attackers in battles the game marks lost cost more men than the enemy's; "
                            "a day of it is a day lost"),
    "peace_conference_open": ("gameplay", "peace", 0, 0, "a peace conference waits for its demands"),
    "events_open": ("idling", "events", 2, 3, "an open event blocks other input"),
    "events_or_decisions_timeout": ("idling", "events", 2, 3, "a choice left to time out is the game's choice"),
    "executor_repeated_refusal": ("tool_use", "ledger", 3, 7,
                                  "an order refused three times for the same reason will not pass unchanged"),
    "plan_item_blocked": ("gameplay", "plan", 14, 30, "a plan row the executor cannot carry out"),
    # --- tool use, technical and duplicates (from the logs) -----------------------------------
    "invalid_arguments": ("tool_use", None, 1, 1,
                          "the next call of the tool should use the corrected form"),
    "refusal_retried_unchanged": ("tool_use", None, 1, 3,
                                  "an order refused and sent again unchanged meets the same refusal"),
    "precondition_unmet": ("tool_use", None, 1, 3,
                           "the tool was called again while the cause of its last refusal still held"),
    "readback_no_change": ("tool_use", None, 3, 7,
                           "the order's read-back showed no change: the game did not take it"),
    "noop_call": ("duplicate", None, 7, 7,
                  "an order for what already holds costs input time and changes nothing"),
    "duplicate_action": ("duplicate", None, 7, 7,
                         "a verified order sent again unchanged changes nothing and costs input time"),
    "tool_failing": ("technical", None, 1, 1, "a failing tool hides the state or loses the order"),
    "tool_below_history": ("technical", None, 1, 1,
                           "the tool succeeds less often in this run than in earlier ones: something changed"),
    "tool_timeout": ("technical", None, 1, 1, "a timed-out call holds the input lane"),
    "save_failing": ("technical", "saves", 0, 0,
                     "a campaign without a working save cannot be segmented or recovered"),
    "read_errors": ("technical", None, 1, 1, "a read that fails leaves the snapshot blind to its part"),
    "stale_rows": ("technical", "executor", 3, 7,
                   "rows the executor still lists whose subject is gone (a battle, a war, an army) hide what is "
                   "wrong now and wake lanes for nothing"),
    "game_not_advancing": ("technical", None, 0, 0, "the game runs unpaused but its date stands still"),
    "input_menu_tracking": ("technical", None, 0, 0,
                            "a key the system took put the game into menu tracking and stopped its clock"),
    "memory_growth": ("technical", None, 0, 0, "the game slows and crashes as its memory nears the limit"),
    "executor_silent": ("technical", "executor", 30, 30,
                        "the executor acted on nothing for a month while things stayed open"),
}

# What each class's subject is, so that the end of its condition has a cause (closure.py): the
# snapshot reader of the kind says whether it was answered, lost or cannot be told.
#   pool      a capacity of our own (a slot, factories, points, a plan row): it cannot be lost, so
#             its condition ending means it was used
#   state     an own state (subject: the state id)
#   army      an army (subject: its name); group: an army group
#   province  a battle (subject: its province)
#   enemy     a country we fight (subject: its tag)
#   fleet     task forces (subject or numbers.members: their names); wing: air wings, the same
#   equipment an equipment archetype the divisions lack or burn (subject; none: the whole stockpile)
#   stack     an overstacked province (subject: the province id; the divisions that stood in it)
#   supply    the supply of an army (subject: its name) or of the whole field (no subject)
# Units that can be destroyed (armies, groups, fleets, wings) share one rule: still in the roster
# is answered, gone by our own order or with their contents under another name is reorganised,
# otherwise lost. A code not listed here closes as ended_unknown and never teaches "worked".
_POOL = (
    "research_slot_idle", "military_factories_unassigned", "free_military_factories", "civilian_factories_idle",
    "free_civilian_factories", "dockyards_unassigned", "free_dockyards", "command_power_at_cap",
    "political_power_unspent", "decisions_available", "doctrine_affordable", "doctrines_available",
    "special_project_idle", "special_project_available", "scientist_unassigned", "mio_traits",
    "modify_officer_corps", "intel_no_network_abroad", "outdated_equipment_in_production",
    "missing_equipment_production", "experience_unspent", "doctrine_track_complete", "manpower_idle",
    "manpower_surplus", "operatives_home_only", "decryption_idle", "special_project_kind_without_facility",
    "conscription_above_need", "officer_corps_slot_empty", "plan_row_no_line", "train_line_missing",
    "special_project_facility_idle", "no_national_focus", "import_above_need", "air_reserve_unused",
    "no_crypto_is_being_decrypted", "resource_deficit", "insufficient_resources", "unfulfilled_import_requests",
    "events_open", "events_or_decisions_timeout", "doctrine_done_not_held",
    "deployment_ready",   # test beds: trained divisions waiting to deploy; deploying them uses the pool
    "lane_due_idle", "lane_wait_outlived", "lane_silent", "read_errors",
    "idle",   # the idle rows (idle_rows.py): `idle:<fact>`, used when a read shows the fact used
    # a lane's own silence: any order of the lane is its answer
    "war_orders_silent", "executor_silent",
    # game alerts named by their own rule
    "operative_recruitable", "no_divisions_in_training", "research_slot_available", "can_assign_field_marshal",
)
SUBJECT_KIND = dict({c: "pool" for c in _POOL}, **{
    "threatened_state_undefended": "state", "own_state_enemy_held": "state", "default_overcommitted": "army",
    "army_without_general": "army", "army_without_order": "army", "front_without_divisions": "army",
    "offensive_at_own_state": "army", "offensive_off_line": "army", "planning_near_zero": "army",
    "order_not_executing": "army", "army_outside_group_front": "army", "army_over_limit": "army",
    "arrow_not_executing": "army",
    "army_group_without_field_marshal": "group", "group_over_limit": "group",
    "battle_reserve_waiting": "province", "battle_across_river": "province", "battle_being_lost": "province",
    "battle_low_organisation": "province",
    "losing_exchange": "enemy", "victory_points_flat": "enemy", "war_losing": "enemy",
    "naval_task_force_idle": "fleet", "fleet_training_at_war": "fleet", "reserve_fleet_ships": "fleet",
    "admiral_assignable": "fleet",
    "air_wings_without_mission": "wing", "air_away_from_front": "wing",
    "division_no_equipment": "equipment", "equipment_short": "equipment", "equipment_depleting": "equipment",
    "province_overstacked": "stack", "checkpoint_missed": "checkpoint",
    "supply_collapsing": "supply", "starving_hubs_low": "supply",
})


def subject_kind(code):
    """The declared subject kind of an issue code (`game_alert:<name>` by the alert's own rule), or
    None when the class declares none."""
    code = str(code or "")
    name = alert_name(code)
    if name:
        return SUBJECT_KIND.get(name) or SUBJECT_KIND.get(family(name))
    if code.startswith("duty:"):
        # the executor's own row for a class (duty:<class>:<subject>): the class's kind
        code = code[5:]
    return SUBJECT_KIND.get(code) or SUBJECT_KIND.get(code.split(":", 1)[0])


# unknown codes (a game alert, a mod's alert): idling, owned by the alerts lane
DEFAULT_RULE = ("idling", "alerts", 14, 30, "the game flags it; two weeks of a flag no rule clears is an omission")

# what each lane's actions look like in the executor's ledger (action kinds start with these)
LANE_KINDS = {
    "research": ("research",), "focus": ("focus",), "production": ("production",),
    "construction": ("construction", "railway"), "dockyards": ("production",), "convoys": ("production",),
    "command": ("army_commander", "general"), "seams": ("general_trait", "army_commander"),
    "politics": ("politics",), "decisions": ("decision",), "extras": ("doctrine", "special_project"),
    "mio_traits": ("mio",), "officer_corps": ("officer",), "air_plan": ("air",), "navy": ("fleet", "admiral"),
    "war": ("army", "air"), "intelligence": ("operative", "intel"), "designs": ("design",),
    "trade": ("trade",), "occupation": ("occupation",), "events": ("event",), "training": ("train", "template"),
    "strategy": (), "plan": (), "gate": (), "peace": ("peace",), "alerts": (), "ledger": (), "saves": ("save",),
    "executor": (), "logistics": ("army_motorization",), "formations": ("division_disband", "template_edit"),
}

# tools a response may use, by lane (the allowed responses of an escalation packet)
LANE_TOOLS = {
    "research": ["hoi4_research_start"], "production": ["hoi4_production_add", "hoi4_production_set"],
    "construction": ["hoi4_construction_add", "hoi4_railway_build"],
    "dockyards": ["hoi4_production_add", "hoi4_production_set"], "convoys": ["hoi4_production_add"],
    "command": ["hoi4_army_commander"], "seams": ["hoi4_general_trait", "hoi4_army_commander"],
    "politics": ["hoi4_politics_choose"], "decisions": ["hoi4_decision_take"],
    "extras": ["hoi4_doctrine_adopt", "hoi4_special_project_assign"], "mio_traits": ["hoi4_mio_trait", "hoi4_mio_policy"],
    "officer_corps": ["hoi4_officer_corps"], "air_plan": ["hoi4_air_mission", "hoi4_air_rebase"],
    "navy": ["hoi4_fleet_mission", "hoi4_fleet_region", "hoi4_fleet_assign", "hoi4_fleet_admiral"],
    "war": ["hoi4_army_front", "hoi4_army_offensive", "hoi4_army_plan", "hoi4_army_move",
            "hoi4_army_fallback"],
    "intelligence": ["hoi4_operative_assign"], "designs": ["hoi4_design_set_production"],
    "trade": ["hoi4_trade"], "occupation": ["hoi4_occupation_law"], "events": ["hoi4_event_choose"],
    "training": ["hoi4_train"], "saves": ["hoi4_save"], "focus": ["hoi4_focus_start"],
    "logistics": ["hoi4_production_add", "hoi4_production_set", "hoi4_army_motorization"],
    "formations": ["hoi4_division_disband", "hoi4_template_edit"],
}

# judgement calls: the named alternatives a rule cannot rank (the escalation offers them)
ALTERNATIVES = {
    "province_overstacked": [
        "widen the front: give the formation's front more of the border (plan edit: front own_states)",
        "split the group: a second formation takes part of the divisions (plan edit: operation group_cap)",
        "move the surplus to the second line or the neighbouring provinces (hoi4_army_move)",
    ],
    "war_losing": [
        "hold and recover: stop the offensive on that front until organisation, supply and planning return "
        "(hoi4_army_plan stop; plan edit: war.rest)",
        "move force to it: the plan yields divisions, air or armour from a quieter front (plan edit: formation rows)",
        "change the aim: a nearer objective or a defensive line the value can hold (plan edit: offensive target_line "
        "or defense_lines)",
    ],
    "losing_exchange": [
        "stop attacking on that front and hold until planning and organisation recover (hoi4_army_plan stop)",
        "shift the main effort to the sector the enemy holds weakest (plan edit: offensive target_line)",
        "bring armour or air support to the sector (plan edit: formation or air_plan rows)",
    ],
    "victory_points_flat": [
        "move the arrow to the victory-point provinces behind the line (plan edit: offensive target_line)",
        "add the armour reserve as a spearhead on the stalled sector (plan edit)",
        "accept the stall and redirect to the next enemy (plan edit: operation order)",
    ],
    "own_state_enemy_held": [
        "counterattack with the nearest reserve (hoi4_army_offensive)",
        "fall back to a defensible line and hold (hoi4_army_fallback)",
    ],
    "supply_collapsing": [
        "halt the attack until the railway and trucks catch up (hoi4_army_plan stop)",
        "build or repair the railway to the front (hoi4_railway_build)",
        "thin the attacking stack (hoi4_army_move)",
    ],
    "force_behind_plan": [
        "raise the training queues of the plan's templates (plan edit: training caps)",
        "move the operation's date later (plan edit: operation when)",
    ],
    "doctrine_done_not_held": ["update a binary that reads the doctrine back (the executor reopens the entry)",
                               "adopt it by hand with hoi4_doctrine_adopt (replace for a grand doctrine)"],
    "checkpoint_missed": ["revise the plan's later rows that assume the checkpoint (plan edit)",
                          "take the contingency the plan names for it"],
}


# the game's alert and the sitrep's own finding for the same thing: one family
FAMILY = {
    "free_military_factories": "military_factories_unassigned", "free_civilian_factories": "civilian_factories_idle",
    "free_dockyards": "dockyards_unassigned", "doctrines_available": "doctrine_affordable",
    "special_project_available": "special_project_idle", "insufficient_resources": "resource_deficit",
}


def family(code):
    return FAMILY.get(code, code)


# game alerts the rules above do not name under the alert's own code
ALERT_RULES = {
    "operative_recruitable": ("idling", "intelligence", 14, 30, "an operative slot left empty builds no network"),
    "no_divisions_in_training": ("idling", "training", 14, 30, "manpower and factories make no division"),
    "not_enough_garrison": ("gameplay", "occupation", 14, 30, "resistance grows where the garrison is short"),
    "research_slot_available": ("idling", "research", 1, 1, "a day without research in a slot is lost"),
    "can_assign_field_marshal": ("idling", "command", 3, 14, "a group without a field marshal plans and fights without him"),
}


def alert_name(code):
    """The game alert a `game_alert:<name>[:<subject>]` issue code stands for, else None."""
    if not code.startswith("game_alert:"):
        return None
    return code.split(":", 2)[1] or None


def rule(code):
    # a game alert is owned by the lane of its own rule (or its sitrep family's): with the prefix
    # every alert fell to the default "alerts" lane no executor lane owns, and doctrines, MIO
    # traits, the officer corps, decisions, operatives and dockyards stayed flagged for a whole
    # war (t1939k, 24 Nov 2026)
    name = alert_name(code)
    if name:
        return RULES.get(name) or RULES.get(family(name)) or ALERT_RULES.get(name) or DEFAULT_RULE
    if code.startswith("idle:"):
        # an idle row (idle_rows.py): its fact's lane and deadlines
        from .idle_rows import FACTS
        f = FACTS.get(code.split(":")[1])
        if f:
            return ("idling",) + f
    base = code.split(":", 1)[0]
    return RULES.get(code) or RULES.get(base) or DEFAULT_RULE


def deadline_days(code, at_war):
    cls, lane, war_days, peace_days, why = rule(code)
    return (war_days if at_war else peace_days), why


def lane_of(code, tool=None):
    lane = rule(code)[1]
    if lane:
        return lane
    if tool:
        t = tool[5:] if tool.startswith("hoi4_") else tool
        for name, kinds in LANE_KINDS.items():
            if any(t.startswith(k) for k in kinds if k):
                return name
    return None


def executor_owner_lane(numbers):
    """The executor lane an omission row names as its owner (`owner_rule` of a row, `owner` of a
    lane-wait finding), or None for the player's rows and findings without one. The executor knows
    which of its rules owns a row; the code's default lane does not (t1939n, 27 Nov 2026: the
    training, intelligence and decryption rows went to the lane "alerts", which no executor lane
    answers, and stayed open 118-158 days)."""
    owner = str((numbers or {}).get("owner_rule") or (numbers or {}).get("owner") or "").strip()
    if not owner or owner.startswith("player") or owner == "server omissions":
        return None
    return owner


def class_of(code):
    return rule(code)[0]


# error codes that say the CALL was wrong (tool use), as against the game or the GUI failing
USE_CODES = ("invalid_arguments", "invalid_target", "unknown_", "use_", "owned_by_operation",
             "template_unknown", "region_not_found", "not_offered", "missing_argument")
# error codes that say a precondition did not hold (the same call can pass later)
PRECONDITION_CODES = ("events_open", "insufficient_", "no_free", "no_enabled", "operative_busy", "air_base_full",
                      "ai_would_refuse", "action_disabled", "event_covered")
NOOP_CODES = ("nothing_to_change", "already_")
TECH_CODES = ("input_readback_failed", "invalid_gui", "timeout", "call_failed", "gui_", "building_select_failed",
              "input_geometry", "action_not_applied", "action_diverged", "platform_", "watcher_unavailable")


def error_kind(code):
    c = str(code or "")
    if any(c.startswith(p) for p in NOOP_CODES):
        return "noop"
    if any(c.startswith(p) for p in USE_CODES):
        return "tool_use"
    if any(c.startswith(p) for p in PRECONDITION_CODES):
        return "precondition"
    return "technical"


# the executor lane that acts on a checkpoint's first must, by its predicate's kind: a missed
# checkpoint whose must is a focus goes to the focus lane (the executor puts that focus first,
# plan_run revise_missed), not to the gate alone (t1939n, 27 Nov 2026: missed checkpoints sat in
# lane "gate" with "no reason given" while their focuses waited behind others)
CHECKPOINT_LANES = (
    ("focus_completed", "focus"), ("focus", "focus"), ("has_tech", "research"), ("research", "research"),
    ("decision", "decisions"), ("controls_state", "war"), ("capitulated", "war"), ("at_war_with", "war"),
    ("owns_state", "war"), ("divisions", "training"), ("fielded", "training"), ("factories", "construction"),
    ("building", "construction"), ("idea", "politics"), ("law", "politics"), ("advisor", "politics"),
)


def checkpoint_lane(musts):
    """The executor lane owning a missed checkpoint: the first must whose predicate kind is known,
    else "gate" (the plan itself must change)."""
    for m in musts or []:
        head = str(m).split(":", 1)[0].strip().lower()
        for kind, lane in CHECKPOINT_LANES:
            if head.startswith(kind):
                return lane
    return "gate"
