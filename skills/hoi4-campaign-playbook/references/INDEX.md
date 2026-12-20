# Playbook index — find the right rule fast

| Situation | Open |
|---|---|
| Setting up a campaign, FAIR vs META, banned and META-only tricks | rules-and-modes.md |
| META run: every known exploit in one line (how, effect, works/unclear/patched on 1.19.4) | exploits.md |
| Every tactic in one line, with the section that explains it | tactics.md |
| Which levers a plan can ask for, a tool carries out and a live run has verified; what is blocked and who closes it | ../gap-register.json (page: docs/dev/GAP_REGISTER.md) |
| First years of a nation (GER, ITA, JAP, SOV, ENG, USA, FRA, POL, HUN, ROM, CHI, SWE, ETH, MAN, YUG, BRA, MEX) | nation-openers.md |
| Declaring daily standing plans, what wakes the model | operating-loop.md |
| What to build first, laws, consumer goods, resources, PP | economy-build-orders.md |
| Which tech/doctrine next, special projects, MIOs | research-doctrines-projects.md |
| Designing divisions, factory counts per equipment, training | templates-equipment-production.md |
| Low supply, rails, hubs, army structure, garrisons | supply-logistics-deployment.md |
| Which divisions to keep, disband or train; armies by role, generals, field marshals, occupation law | army-organisation.md |
| Fighting a war tick by tick (fronts, encirclement, game alerts) | war-operating-loop.md |
| Planning a war, encirclement, air/naval, invasion, peace conference | war-air-naval-peace.md |
| Advisors, decisions, diplomacy, factions, espionage, formables | politics-diplomacy-espionage.md |
| Germany / Japan / Nationalist China / Poland dated plan + checkpoints | germany-fair.md / japan-fair.md / china-fair.md / poland-meta.md |
| Italo-Ethiopian War 1936 (By Blood Alone): missions, deadlines, victory points, supply, the Christmas offensive | italo-ethiopian-war.md |
| Italy conquers Ethiopia / Ethiopia pushes Italy out of Africa (1936): dated plans, VP order, construction triggers | ../plans/italy-ethiopia-1936.md / ../plans/ethiopia-italy-1936.md (+ .plan.json) |
| Ready-made validated standing plan (Germany 1936-38) | ../plans/germany-fair-1936-1938.md (+ .plan.json; check with scripts/validate_plan.py) |
| Writing, reviewing or revising a plan for any tag, date and goal (dossier, facts CLI, lint, critic) | ../../hoi4-strategist/SKILL.md |
| No typed tool for it (a mod's panel, a new mechanic): find, act with a proof, keep a skill | learning-workflow.md |
| What the tools can and cannot do yet | ../../docs/PLAYBOOK_TOOL_GAPS.md |
| Live failures a plan must prevent, with the lint rule for each (one JSON object per line) | lessons.jsonl (lint: scripts/hoi4facts/lint_plan.py) |

## Ten rules that decided past failed campaigns
1. Equipment, not division count, wins: size training to equipment production.
2. Draw fronts for EVERY border and coast before declaring any war.
3. Spend political power; never bank it past a purchase you need.
4. Keep research slots, focus, construction and production lines full.
5. Watch consumer goods and supply; fix before they hurt.
6. Start the main war early (1939), not 1941.
7. Verify unit positions, not just orders.
8. Answer event pop-ups promptly; log the event title.
9. Keep home defence; never send every army abroad.
10. Verify every action with a read; never retry uncertain input blindly.
