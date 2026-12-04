Test-plan fixtures (hoi4_live/testplan, tests/test_testplan.py): a stand-in game folder and a tiny invented mod,
"Plan Sample", with defects placed on purpose (no real mod content):
- pls.2.t has no localisation; pls.2's picture GFX_pls_missing_picture is defined nowhere; pls.2 fires pls.9,
  which does not exist;
- GFX_pls_rearm_icon's texture file is missing; pls.1.d opens a colour code and never closes it;
- PLS_peace_desc is missing; PLS_peace reads the flag pls_peace_vote, which nothing sets.
plan.json is the worked example of modding-research-1204/TEST-PLAN-SPEC.md.
