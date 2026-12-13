#!/usr/bin/env python3
"""post_rules.py [MODULE_C]: static checks of the module's post and hello (macos/module.c), offline.

F92 (live J1, 10 Dec): every typed, typed_land and typed_navair act was refused with "this op takes no vals" because
be_post2's family chain had no branch for them and its last rule refuses any vals; and the typed_land read-backs were
missing from the hello because the seat T2 block wrote at the offset the seat T3 block had not advanced.
  1. be_post2 sends the field-built families to cmd2_fields_args (core/cmd2.c, the rule tools/gate_test.c runs for every
     act with its values) BEFORE the generic `else if (nv) why = "this op takes no vals"`.
  2. every seat block of the hello re-reads the end of the text (`at = strlen(out);`) before it writes.
Both fail on 8de65c5f."""
import os, re, sys
src = open(sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', 'macos', 'module.c')).read()
fails = []
def check(name, ok):
    print(('PASS ' if ok else 'FAIL ') + name)
    if not ok: fails.append(name)
# c10 seat H: be_post2's validation moved into post2_prepare (a batch prepares many before one main-thread job)
start = src.find('static job2_t *post2_prepare(')
if start < 0:
    start = src.find('static int be_post2(')
body = src[start:src.find('\n}\n', start)] if start >= 0 else ''
fam = body.find('cmd2_fields_family(ct->spec)')
generic = body.find('} else if (nv) why = "this op takes no vals";')
check('post: the field-built families reach cmd2_fields_args before the generic no-vals rule',
      fam >= 0 and generic > fam and 'cmd2_fields_args(ct->spec' in body[fam:generic])
job = src[src.find('static void run_job2('):] if 'static void run_job2(' in src else src
check('job: the selection array of one-command rows comes from cmd2_selection_array (F92b: typed_navair posted an empty task force list)',
      'if (cmd2_selection_array(ct->spec)) {' in src)
m = re.search(r'unsigned char valid = .*?if \(!valid\) \{(.*?)continue;', src, re.S)
check('job: a refusal by the game\'s own check is named (the class and its "can do")',
      bool(m) and 'j->reason' in m.group(1) and 'ct->spec->cls' in m.group(1))
h0 = src.find('/* ---- seat T */', src.find('typed_reads') - 400)
h1 = src.find('/* ---- end of the seat hello keys */', h0)
blocks = re.split(r'/\* ---- seat T\d? \*/', src[h0:h1])[1:]
check('hello: three seat blocks', len(blocks) == 3)
for i, b in enumerate(blocks):
    first = b.find('snprintf(')
    check(f'hello: seat block {i + 1} re-reads the end of the text before writing', first > 0 and 'at = strlen(out);' in b[:first])
# K1 war bed (1.20.2): 20 of 25 battle-plan posts and every army-group post read "not seen executed after 3 s"; each held
# the module's one channel (and the core's picture behind it) for 3 s, and was then answered not ok, so the caller
# counted a posted order as refused and sent it again.
fin = src[src.find('static int post2_finish('):]
fin = fin[:fin.find('\n}\n')]
check('finish: no read-back waits 3 s (a budget from the request, shorter in a batch)',
      '3000000' not in fin and 'RB_BUDGET_BATCH_US' in fin and 'first-- > 0' in fin)
check('finish: a posted request whose effect is not seen yet is still ok (posted), never refused',
      re.search(r'int ok = j->ran && !j->unexplained && j->refused == 0 && j->posted == j->n;', fin) is not None)
check('army-group read-back: the parent field AssignToArmyGroup\'s own execution compares (common group_parent_ptr_off)',
      'fronts.group_parent_off' not in src and src.count('g_t.st2.common.group_parent_ptr_off') >= 3)
print('POST RULES ALL PASS' if not fails else f'POST RULES FAILED ({len(fails)})')
sys.exit(1 if fails else 0)
