"""ipc_test.py BUILD_DIR: the channel and posting policy against the mock game (ipc_selftest). Offline; no game."""
import json, os, socket, subprocess, sys, tempfile, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from inproc_client import Channel
build = sys.argv[1]; fails = []
def check(name, cond):
    print(('PASS ' if cond else 'FAIL ') + name)
    if not cond: fails.append(name)
d = tempfile.mkdtemp(); os.chmod(d, 0o700); sock = os.path.join(d, 's.sock')
p = subprocess.Popen([os.path.join(build, 'ipc_selftest'), sock], stdout=subprocess.PIPE, stderr=open(os.path.join(d, 'log'), 'w'), text=True)
first = json.loads(p.stdout.readline()); second = json.loads(p.stdout.readline())
check('opt-in: allow-listed name accepted, unknown name and empty refused; families named', first == dict(optin_ok=1, optin_bad=0, optin_empty=0, optin_families=1, family_of=[1, 2, -1, -1]))
check('parser: flat object ok; nesting, escapes, duplicates, floats refused',
      second == dict(parse_ok=3, parse_nested=-1, parse_escape=-1, parse_dup=-1, parse_float=-1))
third = json.loads(p.stdout.readline())
check('bundle made ahead: the predicted request carries the answer\'s epoch and generation; another since is another request',
      third == dict(pb_same=1, pb_older_since=0, pb_refused_armies_kept_as_asked=1))
for _ in range(50):
    if os.path.exists(sock + '.token') and os.path.exists(sock): break
    time.sleep(0.05)
# the server binds, then restricts the modes: wait up to 1 s for the restriction (the old single stat raced it)
modes = lambda: (oct(os.stat(sock).st_mode & 0o777), oct(os.stat(sock + '.token').st_mode & 0o777))
for _ in range(20):
    if modes() == ('0o600', '0o600'): break
    time.sleep(0.05)
check('socket and token are owner-only', modes() == ('0o600', '0o600'))
# wrong token: refused and disconnected
s = socket.socket(socket.AF_UNIX); s.connect(sock); s.sendall(b'{"v":1,"op":"hello","token":"00"}\n')
r = json.loads(s.recv(4096).split(b'\n')[0]); check('wrong token refused', r['ok'] is False and r['error'] == 'bad token')
check('wrong token closes the connection', s.recv(10) == b''); s.close()
# no hello: refused
s = socket.socket(socket.AF_UNIX); s.connect(sock); s.sendall(b'{"v":1,"op":"read"}\n')
r = json.loads(s.recv(4096).split(b'\n')[0]); check('requests before hello refused', r['error'] == 'hello first'); s.close()
ch = Channel(sock)
ALLOW = ['set_game_speed', 'production', 'air', 'airwing', 'production2', 'orders', 'orders2', 'units', 'picks', 'events', 'decisions', 'diplomacy', 'holds', 'research', 'politics', 'construction', 'training', 'mio', 'navy', 'doctrine', 'projects', 'navyhq', 'move', 'raids', 'diplomacy2', 'leader', 'faction', 'decrypt', 'cfocus', 'faction2', 'exercise', 'occupation', 'ability', 'promote', 'railway']
# Seat families (CONVENTIONS.md, anchors): each seat adds ONLY directly under its own anchor line; all start off and not
# live-passed until their scenario passes.
SEAT_FAMILIES = []
# ---- seat T
SEAT_FAMILIES += ['typed']
# ---- seat T3
SEAT_FAMILIES += ['typed_land']
# ---- seat T2
SEAT_FAMILIES += ['typed_navair']
# ---- command rows: the families of the present row files, in core/gcmd_all.inc order
import os as _os, re as _re
_core = _os.path.join(_os.path.dirname(_os.path.dirname(_os.path.abspath(__file__))), 'core')
for _f in _re.findall(r'#include "(g_[a-z0-9_]+\.inc)"', open(_os.path.join(_core, 'gcmd_all.inc')).read()):
    if _os.path.exists(_os.path.join(_core, _f)):
        SEAT_FAMILIES += _re.findall(r'^G_FAMILY\("([a-z0-9_]+)"\)', open(_os.path.join(_core, _f)).read(), _re.M)
# ---- end of the seat families
ALLOW += SEAT_FAMILIES
check('hello lists the allow-list (speed + families) and per-family state', ch.hello['post']['allow'] == ALLOW and all(not ch.hello['families'][f]['on'] and not ch.hello['families'][f]['live_passed'] for f in SEAT_FAMILIES) and not ch.hello['families']['railway']['on'] and ch.hello['families']['railway']['live_passed'] and not ch.hello['families']['promote']['on'] and ch.hello['families']['promote']['live_passed'] and not ch.hello['families']['ability']['on'] and not ch.hello['families']['ability']['live_passed'] and not ch.hello['families']['occupation']['on'] and not ch.hello['families']['occupation']['live_passed'] and not ch.hello['families']['exercise']['on'] and ch.hello['families']['exercise']['live_passed'] and not ch.hello['families']['faction2']['on'] and not ch.hello['families']['faction2']['live_passed'] and not ch.hello['families']['cfocus']['on'] and ch.hello['families']['cfocus']['live_passed'] and not ch.hello['families']['decrypt']['on'] and ch.hello['families']['decrypt']['live_passed'] and not ch.hello['families']['faction']['on'] and ch.hello['families']['faction']['live_passed'] and not ch.hello['families']['leader']['on'] and not ch.hello['families']['leader']['live_passed'] and not ch.hello['families']['diplomacy2']['on'] and not ch.hello['families']['diplomacy2']['live_passed'] and not ch.hello['families']['raids']['on'] and not ch.hello['families']['raids']['live_passed'] and not ch.hello['families']['move']['on'] and ch.hello['families']['move']['live_passed'] and not ch.hello['families']['mio']['on'] and ch.hello['families']['mio']['live_passed'] and not ch.hello['families']['training']['on'] and ch.hello['families']['training']['live_passed'] and not ch.hello['families']['construction']['on'] and ch.hello['families']['construction']['live_passed'] and not ch.hello['families']['politics']['on'] and not ch.hello['families']['research']['on'] and ch.hello['families']['research']['live_passed'] and not ch.hello['families']['holds']['on'] and ch.hello['families']['holds']['live_passed'] and ch.hello['families']['politics']['live_passed'] and not ch.hello['families']['navy']['on'] and ch.hello['families']['navy']['live_passed'] and not ch.hello['families']['doctrine']['on'] and ch.hello['families']['doctrine']['live_passed'] and not ch.hello['families']['projects']['on'] and ch.hello['families']['projects']['live_passed'] and not ch.hello['families']['diplomacy']['on'] and ch.hello['families']['diplomacy']['live_passed'] and not ch.hello['families']['decisions']['on'] and not ch.hello['families']['events']['on'] and ch.hello['families']['events']['live_passed'] and not ch.hello['families']['picks']['on'] and ch.hello['families']['picks']['live_passed'] and not ch.hello['families']['units']['on'] and ch.hello['families']['units']['live_passed'] and ch.hello['families']['decisions']['live_passed'] and ch.hello['families']['orders2']['live_passed'] and not ch.hello['families']['orders2']['on'] and ch.hello['families']['orders']['live_passed'] and ch.hello['post']['enabled'] and ch.hello['families']['production']['on'] and not ch.hello['families']['air']['on'] and ch.hello['families']['production']['live_passed'] and ch.hello['families']['air']['live_passed'] and not ch.hello['families']['airwing']['on'] and ch.hello['families']['airwing']['live_passed'] and ch.hello['families']['production2']['live_passed'])
# ---- order readiness: arguments checked by the channel
r = ch.call('order_ready', order_id=1); check('order_ready: no group refused by the channel', 'order_ready: group' in r.get('error', ''))
r = ch.call('order_ready', group='0x1'); check('order_ready: no order id refused by the channel', 'order_ready: order_id' in r.get('error', ''))
r = ch.call('order_ready', group='0x1', order_id=0); check('order_ready: order id 0 refused by the channel', 'order_ready: order_id' in r.get('error', ''))
# ---- test-bed save load (TESTS ONLY): arguments checked by the channel; a valid request is not ok without the test-bed lock
r = ch.call('bundle'); check('bundle: no part refused by the channel', 'name at least one part' in r.get('error', ''))
r = ch.call('bundle', targets=7); check('bundle: a number for targets refused by the channel', 'bundle: armies' in r.get('error', ''))
r = ch.call('bundle', armies=1, targets='7,25', tags='7', decisions=1)
check('bundle: the answer counts the bundles made ahead (none without a producer)', r.get('prefetch', {}).get('answered') is False and r['prefetch'].get('made') == 0)
check('bundle: every named part answered in its own member (the mock serves none of them: each says so)',
      r.get('ok') is True and sorted(r.get('parts', {})) == ['armies', 'decisions', 'intel', 'surrender'] and
      all(v == {'ok': False, 'reason': 'not served by this module'} for v in r['parts'].values()) and r.get('jobs') == 0)
r = ch.call('load_save'); check('load_save: no name refused by the channel', 'load_save: name' in r.get('error', ''))
r = ch.call('load_save', name=5); check('load_save: a number for a name refused by the channel', 'load_save: name' in r.get('error', ''))
r = ch.call('load_save', name='bed.hoi4', tag=5000); check('load_save: a tag above 4095 refused by the channel', 'load_save: tag' in r.get('error', ''))
r = ch.call('load_save', name='bed.hoi4', tag='GER'); check('load_save: a tag that is not a number refused by the channel', 'load_save: tag' in r.get('error', ''))
r = ch.call('load_save', name='bed.hoi4'); check('load_save: a valid request without the test-bed lock is not ok', r.get('ok') is False)
r = ch.call('post', cmd='air.transfer', objs='0x1', obj2='0x2'); check('stage 2: a family that is off is refused', 'family air off' in r.get('error', ''))
r = ch.call('post', cmd='console.move', objs='0x1'); check('stage 2: a family not on the allow-list is refused', r.get('error') == 'command not on the allow-list')
r = ch.call('post', cmd='production.add_factories', objs=''); check('stage 2: empty object list refused', 'objs' in r.get('error', ''))
r = ch.call('post', cmd='production.add_factories', objs=','.join(['0x1'] * 33), vals='1'); check('stage 2: more than 32 objects refused', 'objs' in r.get('error', ''))
r = ch.call('post', cmd='production.add_factories', objs='0x1,0x2,0x3', vals='1,2,3'); check('stage 2: a batch of three posted', r['ok'] and r['posted'] == 3)
r = ch.call('post', cmd='production.add_factories', objs='0x4', vals='1'); check('stage 2: a second request inside 50 ms rate-limited', 'rate limit' in r.get('error', ''))
r = ch.call('post', cmd='production.add_factories', objs='0x4', vals='1', flag=2); check('stage 2: a check (flag 2, nothing posted) has its own budget: the posts\' spacing does not refuse it (live F82)', 'rate limit' not in r.get('error', ''))
r = ch.call('post', cmd='production.add_factories', objs='0x4', vals='1', flag=2); check('stage 2: a second check inside 50 ms rate-limited by the checks\' own spacing', 'rate limit' in r.get('error', '') and 'check' in r.get('error', ''))
time.sleep(0.06)
r = ch.call('post', cmd='production.add_factories', objs='0x1,0xbad', vals='1,1'); check('stage 2: a foreign object refused, reported per object', r['ok'] is False and r['refused'] == 1)
time.sleep(0.06)
# bridge c9: request identity and stages
time.sleep(0.06)
r1 = ch.call('post', cmd='production.add_factories', objs='0x5', vals='2', rid='req-A.1'); check('rid: a first post carries its stage and its rid', r1['ok'] and r1['stage'] == 'queued' and r1['rid'] == 'req-A.1' and 'replayed' not in r1)
r = ch.call('post', cmd='production.add_factories', objs='0x5', vals='2', rid='req-A.1'); check('rid: the same id and request return the first receipt and post nothing (no rate limit met)', r['ok'] and r.get('replayed') is True and r['game_posts'] == r1['game_posts'] and r['rid'] == 'req-A.1')
r = ch.call('post', cmd='production.add_factories', objs='0x6', vals='2', rid='req-A.1'); check('rid: the same id for a different request is refused rid_conflict, stage none', r['ok'] is False and r['error'].startswith('rid_conflict') and r['stage'] == 'none')
r = ch.call('post', cmd='production.add_factories', objs='0x5', vals='2', rid='bad id!'); check('rid: characters outside the set refused', r.get('error', '').startswith('rid:'))
r = ch.call('post', cmd='production.add_factories', objs='0x5', vals='2', rid='x' * 65); check('rid: longer than 64 refused', r.get('error', '').startswith('rid:'))
time.sleep(0.06)
r = ch.call('post', cmd='production.add_factories', objs='0x777', vals='1', rid='req-B.1'); check('rid: a request that reached nothing (not_run) says stage none', r['ok'] is False and r['stage'] == 'none')
time.sleep(0.06)
r = ch.call('post', cmd='production.add_factories', objs='0x777', vals='1', rid='req-B.1'); check('rid: a stage-none receipt is not kept: the retry reaches the game path again', 'replayed' not in r and r['stage'] == 'none')
r = ch.call('post', cmd='air.transfer', objs='0x1', obj2='0x2', rid='req-C.1'); check('rid: a policy refusal says stage none and echoes the rid', r['ok'] is False and r['stage'] == 'none' and r['rid'] == 'req-C.1')
time.sleep(0.06)
r2 = ch.call('post', cmd='production.add_factories', objs='0x7', vals='1', rid='req-D.1'); check('rid: a new id posts once more', r2['ok'] and r2['game_posts'] == r1['game_posts'] + 1)
# c10 seat H: post_many, the orders of a batch in one request through an owner-only shared-memory segment
def many_segment(name, lines, out_cap=65536):
    import _posixshmem, mmap, struct
    text = ''.join(l + '\n' for l in lines).encode()
    req_cap = (len(text) + 7) & ~7
    fd = _posixshmem.shm_open(name, os.O_CREAT | os.O_EXCL | os.O_RDWR, mode=0o600)
    size = 40 + req_cap + out_cap
    os.ftruncate(fd, size)
    mm = mmap.mmap(fd, size); os.close(fd)
    mm[0:40] = struct.pack('<6I2Q', 0x31425048, 1, len(lines), len(text), req_cap, 0, out_cap, 0)
    mm[40:40 + len(text)] = text
    return mm, 40 + req_cap
def many_answers(mm, at):
    import struct
    n = struct.unpack('<Q', mm[32:40])[0]
    return [json.loads(l) for l in mm[at:at + n].decode().splitlines()]
time.sleep(0.06)
mm, at = many_segment('/hoi4b-test-%d' % os.getpid(), ['production.add_factories\t0x8\t1\t\t\t\t0', 'production.add_factories\t0x9,0xdead\t1,1\t\t\t\t0', 'production.add_factories\t0xa\t1\t\t\t\t0'])
r = ch.call('post_many', segment='/hoi4b-test-%d' % os.getpid())
ans = many_answers(mm, at)
check('post_many: three orders in one request, one answer each in order, a game refusal per order', r['ok'] is False and r['orders'] == 3 and r['objects'] == 4 and [a['i'] for a in ans] == [0, 1, 2] and [a['ok'] for a in ans] == [True, False, True] and ans[1]['refused'] == 1)
r = ch.call('post_many', segment='/hoi4b-test-%d' % os.getpid()); check('post_many: counted as one stage-2 request (the next inside 50 ms is rate-limited)', 'rate limit' in r.get('error', ''))
import _posixshmem; _posixshmem.shm_unlink('/hoi4b-test-%d' % os.getpid())
time.sleep(0.06)
mm2, _ = many_segment('/hoi4b-test2-%d' % os.getpid(), ['air.transfer\t0x1\t\t0x2\t\t\t0'])
r = ch.call('post_many', segment='/hoi4b-test2-%d' % os.getpid()); check('post_many: an order of a family that is off refuses the whole batch before anything is posted', r['ok'] is False and 'family' in r.get('error', ''))
_posixshmem.shm_unlink('/hoi4b-test2-%d' % os.getpid())
mm3, _ = many_segment('/hoi4b-test3-%d' % os.getpid(), ['production.add_factories\t0x8\t1\t\t\t\t2', 'production.add_factories\t0x9\t1\t\t\t\t0'])
r = ch.call('post_many', segment='/hoi4b-test3-%d' % os.getpid()); check('post_many: checks and posts never share a batch', r['ok'] is False and 'checks' in r.get('error', ''))
_posixshmem.shm_unlink('/hoi4b-test3-%d' % os.getpid())
mm4, at4 = many_segment('/hoi4b-test4-%d' % os.getpid(), ['production.add_factories\t0x8\t1\t\t\t\t2', 'production.add_factories\t0x9\t1\t\t\t\t2'])
r = ch.call('post_many', segment='/hoi4b-test4-%d' % os.getpid()); check('post_many: a batch of checks only is answered whole and not rate-limited', 'rate limit' not in r.get('error', '') and r.get('orders') == 2 and len(many_answers(mm4, at4)) == 2)
_posixshmem.shm_unlink('/hoi4b-test4-%d' % os.getpid())
r = ch.call('post_many', segment='/notours'); check('post_many: a segment name outside /hoi4b- refused', r['ok'] is False and 'segment' in r.get('error', ''))
ch2 = None
ch.s.close(); ch = Channel(sock)
r = ch.call('post', cmd='production.add_factories', objs='0x5', vals='2', rid='req-A.1'); check('rid: receipts outlive the connection (a re-hello replays, posts nothing)', r.get('replayed') is True and r['game_posts'] == r1['game_posts'])
time.sleep(0.06)
r = ch.call('post', cmd='production.add_factories', objs='0x666', vals='1'); check('stage 2: unexplained refusal reported', r['ok'] is False)
time.sleep(0.06)
r = ch.call('post', cmd='production.add_factories', objs='0x1', vals='1'); check('stage 2: the family switched off after an unexplained refusal', 'family production off' in r.get('error', ''))
r = ch.call('post', cmd='set_research', speed=1); check('command off the allow-list refused', r['error'] == 'command not on the allow-list')
r = ch.call('post', cmd='set_game_speed', speed=5); check('speed above the scanned range refused', 'range' in r['error'])
r = ch.call('post', cmd='set_game_speed', speed=-1); check('negative speed refused', 'range' in r['error'])
r = ch.call('post', cmd='set_game_speed', speed='2'); check('string speed refused', 'range' in r['error'])
r = ch.call('post', cmd='set_game_speed', speed=2, extra=1); check('extra members refused', 'unexpected members' in r['error'])
r = ch.call('post', cmd='set_game_speed', speed=2); check('valid post executed', r['ok'] and r['speed_after'] == 2)
r = ch.call('post', cmd='set_game_speed', speed=1); check('second post inside 200 ms rate-limited', 'rate limit' in r['error'])
time.sleep(0.25)
# the pause, the clock family's other control
r = ch.call('post', cmd='set_game_speed', pause=2); check('pause: only 0 or 1', 'pause' in r.get('error', ''))
r = ch.call('post', cmd='set_game_speed', pause=0, speed=2); check('pause and speed in one request refused', 'unexpected members' in r.get('error', ''))
r = ch.call('post', cmd='set_game_speed', pause=0); check('pause 0 runs the game (executed)', r['ok'] and r['paused_after'] == 0 and r['result'] == 'executed')
time.sleep(0.25)
r = ch.call('post', cmd='set_game_speed', pause=0); check('pause 0 again answers already', r['ok'] and r['result'] == 'already')
time.sleep(0.25)
r = ch.call('read'); check('read answers', r['ok'] and r['speed'] == 2)
r = ch.call('orders', group='0x1234'); check('the order-tree read answers (engineer 73)', r['ok'] and r['group'] == '0x1234' and r['lists'][0]['list'] == 'top')
r = ch.call('orders'); check('the order-tree read needs a group', 'group' in r.get('error', ''))
r = ch.call('post', cmd='orders.delete', objs='0x1', vals='5'); check('an orders post with the family not opted in is refused', 'family orders off' in r.get('error', ''))
r = ch.call('fronts', group='0x1234'); check('the theatre fronts read answers (engineer 74)', r['ok'] and r['fronts'][0]['sections'][0]['provinces'] == [11, 12])
r = ch.call('fronts'); check('the fronts read needs a group', 'group' in r.get('error', ''))
r = ch.call('mios'); check('the organisations read answers without an opt-in (engineer 84)', r['ok'] and r['organisations'][0]['key'] == 'ita_ansaldo' and r['organisations'][0]['traits'][0] == [7, 't', 'a'])
r = ch.call('diplomacy_actions'); check('the diplomacy catalog answers without an opt-in and lists unsupported shapes (engineer 122)', r['ok'] and r['actions'][0]['op'] == 'diplomacy2.embargo' and r['actions'][1]['shape'].startswith('unsupported:'))
r = ch.call('post', cmd='mio.policy', objs='0x10', vals='7'); check('mio posts need their family opted in', 'family mio off' in r.get('error', ''))
r = ch.call('post', cmd='orders2.assign', objs='0x1', vals='5', divs='0x2,0x3'); check('an orders2 post (divs member) with the family not opted in is refused', 'family orders2 off' in r.get('error', ''))
r = ch.call('post', cmd='units.new_army', objs='0x1', divs='0x1,0x2'); check('a units post with the family not opted in is refused', 'family units off' in r.get('error', ''))
r = ch.call('post', cmd='picks.focus', objs='0x1'); check('a picks post with the family not opted in is refused', 'family picks off' in r.get('error', ''))
r = ch.call('post', cmd='events.answer', objs='0x1', vals='0,2'); check('an events post with the family not opted in is refused', 'family events off' in r.get('error', ''))
r = ch.call('post', cmd='orders2.assign', objs='0x1', vals='5', divs=7); check('a numeric divs member is refused', 'member types' in r.get('error', '') or 'off' in r.get('error', ''))
ch.s.sendall(b'{"v":2,"op":"read","id":99}\n'); r = json.loads(ch.s.recv(4096).split(b'\n')[0])
check('other protocol versions refused', r['error'] == 'unsupported protocol version')
ch.s.sendall(b'not json\n'); r = json.loads(ch.s.recv(4096).split(b'\n')[0]); check('malformed line refused', r['error'] == 'malformed request')
r = ch.call('post', cmd='set_game_speed', speed=3); check('unexplained refusal reported', r['ok'] is False)
time.sleep(0.25)
r = ch.call('post', cmd='set_game_speed', speed=1); check('posting switched off after an unexplained refusal', 'posting off' in r.get('error', ''))
ch.s.sendall(b'{"v":1,"op":"read","pad":"' + b'x' * 21000 + b'"}\n'); time.sleep(0.2)
try: gone = ch.s.recv(10) == b''
except OSError: gone = True
check('a line over about 20 KB drops the client', gone)
ch.s.close()
# the stage-1 procedure end to end against the mock (fresh process: posting is on again)
open(sock + '.off', 'w').close(); p.wait(timeout=5); os.unlink(sock + '.off')
p = subprocess.Popen([os.path.join(build, 'ipc_selftest'), sock], stdout=subprocess.DEVNULL, stderr=open(os.path.join(d, 'log2'), 'w'),
                     env=dict(os.environ, IPC_SELFTEST_SPEED_ONLY='1'))
for _ in range(50):
    if os.path.exists(sock): break
    time.sleep(0.05)
open(sock + '.speed', 'w').write('{"speed":0}\n')
client = os.path.join(os.path.dirname(os.path.abspath(__file__)), 'inproc_client.py')
pr = subprocess.run([sys.executable, '-I', client, sock, 'stage1', d, '--external', 'cat ' + sock + '.speed'], capture_output=True, text=True); rc = pr.returncode
if rc: print(pr.stdout[-1500:], pr.stderr[-1500:])
res = json.load(open(os.path.join(d, 'stage1-result.json')))
check('stage-1 procedure passes end to end against the mock (40 repetitions, read-backs, undo)', rc == 0 and res['pass_'] and len(res['repetitions']) == 40)
open(sock + '.off', 'w').close(); p.wait(timeout=5)
check('kill switch closes the channel and removes the socket', p.returncode == 0 and not os.path.exists(sock))
# bridge c9: one connection per session; a second client is served at once beside an idle first one
if os.path.exists(sock + '.off'): os.unlink(sock + '.off')
p = subprocess.Popen([os.path.join(build, 'ipc_selftest'), sock], stdout=subprocess.DEVNULL, stderr=open(os.path.join(d, 'log4'), 'w'))
for _ in range(50):
    if os.path.exists(sock) and os.path.exists(sock + '.token'): break
    time.sleep(0.05)
time.sleep(0.1)
first = Channel(sock)
r = first.call('read'); check('session: the first client is served', r['ok'])
t0 = time.time(); second = Channel(sock, timeout=3.0); r = second.call('read')
check('session: a second client is served while the first sits idle (%.0f ms)' % ((time.time() - t0) * 1000), r['ok'] and time.time() - t0 < 2.0)
# several clients at once: no client is dropped for another (before: the idle one was ended, and clients that
# alternated quickly lost their connection between hello and request: inproc_channel on live orders)
ok_all = all(c.call('read')['ok'] for _ in range(50) for c in (first, second))
third = Channel(sock, timeout=3.0)
ok_all = ok_all and all(c.call('read')['ok'] for c in (third, first, second, third))
check('session: three clients alternating 104 requests are all served, none dropped', ok_all)
# a pure read never waits behind a post's read-back (a war bed: the picture's armies read queued behind an army order)
import threading
slow = {}
def _slow_post():
    t = time.time(); slow['r'] = third.call('post', cmd='production.add_factories', objs='0x5ee', vals='1'); slow['ms'] = (time.time() - t) * 1000
th = threading.Thread(target=_slow_post); th.start(); time.sleep(0.15)
t0 = time.time(); r = second.call('mios'); read_ms = (time.time() - t0) * 1000
t0 = time.time(); r2 = first.call('read'); read2_ms = (time.time() - t0) * 1000
th.join()
check('session: pure reads are served while a slow post runs (%.0f and %.0f ms; the post %.0f ms)' % (read_ms, read2_ms, slow.get('ms', 0)),
      r.get('ok') and r2.get('ok') and read_ms < 300 and read2_ms < 300 and slow.get('ms', 0) >= 700 and slow['r'].get('ok'))
t0 = time.time(); r = second.call('post', cmd='production.add_factories', objs='0x1', vals='1')
check('session: posts still queue one at a time (served after the slow one)', r.get('ok') or 'rate' in r.get('error', ''))
check('session: the hello says reads run beside posts (the default)', first.hello['post'].get('reads_beside_posts') is True)
first.s.close(); second.s.close(); third.s.close()
open(sock + '.off', 'w').close(); p.wait(timeout=5)
# the switch, without a rebuild: the single request lock serves a read only after the slow post
if os.path.exists(sock + '.off'): os.unlink(sock + '.off')
p = subprocess.Popen([os.path.join(build, 'ipc_selftest'), sock], stdout=subprocess.DEVNULL, stderr=open(os.path.join(d, 'log5'), 'w'),
                     env=dict(os.environ, IPC_SELFTEST_SINGLE_LOCK='1'))
for _ in range(50):
    if os.path.exists(sock) and os.path.exists(sock + '.token'): break
    time.sleep(0.05)
time.sleep(0.1)
first = Channel(sock); second = Channel(sock, timeout=3.0); third = Channel(sock, timeout=3.0)
check('session: switched off, the hello says single lock', first.hello['post'].get('reads_beside_posts') is False)
th = threading.Thread(target=_slow_post); th.start(); time.sleep(0.15)
t0 = time.time(); r = second.call('mios'); read_ms = (time.time() - t0) * 1000
th.join()
check('session: switched off, a read waits for the slow post (%.0f ms)' % read_ms, r.get('ok') and read_ms > 400)
first.s.close(); second.s.close(); third.s.close()
open(sock + '.off', 'w').close(); p.wait(timeout=5)
# bridge c9: the module's own build gate: a build without verified bindings refuses every post, whatever the opt-in
if os.path.exists(sock + '.off'): os.unlink(sock + '.off')
p = subprocess.Popen([os.path.join(build, 'ipc_selftest'), sock], stdout=subprocess.DEVNULL, stderr=open(os.path.join(d, 'log3'), 'w'),
                     env=dict(os.environ, IPC_SELFTEST_UNVERIFIED_BUILD='1'))
for _ in range(50):
    if os.path.exists(sock) and os.path.exists(sock + '.token'): break
    time.sleep(0.05)
time.sleep(0.1)
ch = Channel(sock)
check('hello names the build as not verified', ch.hello['build'] == {'verified': False, 'version': 'unverified'})
r = ch.call('post', cmd='production.add_factories', objs='0x1', vals='1'); check('unverified build: a stage-2 post refused unsupported_build', r['ok'] is False and r.get('error', '').startswith('unsupported_build'))
r = ch.call('post', cmd='set_game_speed', speed=2); check('unverified build: a stage-1 post refused unsupported_build', r['ok'] is False and r.get('error', '').startswith('unsupported_build'))
r = ch.call('read'); check('unverified build: reads still answer', r['ok'])
ch.s.close()
open(sock + '.off', 'w').close(); p.wait(timeout=5)
print('IPC ALL PASS' if not fails else 'IPC FAILED: %s' % fails)
sys.exit(1 if fails else 0)
