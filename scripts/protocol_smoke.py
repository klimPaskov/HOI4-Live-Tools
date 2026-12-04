"""Offline stdio startup smoke: native permissions and a game are not needed."""
import json
import os
import subprocess
import sys
import tempfile


def _run(root, mode, messages):
    env = dict(os.environ, HOI4_LIVE_ARTIFACTS=root, HOI4_LIVE_GAME_DIR=root,
               HOI4_LIVE_USER_DIR=root, HOI4_LIVE_CONFIG=os.path.join(root, 'missing.json'))
    env.pop('HOI4_LIVE_MODE', None)
    env.pop('HOI4_LIVE_PLAY_MODE', None)
    if mode == 'campaign':
        env.update(HOI4_LIVE_MODE='campaign', HOI4_LIVE_PLAY_MODE='fair')
    proc = subprocess.run([sys.executable, '-m', 'hoi4_live'],
                          input=''.join(json.dumps(m) + '\n' for m in messages),
                          capture_output=True, text=True, env=env, timeout=30)
    if proc.returncode:
        raise RuntimeError('stdio startup failed: ' + proc.stderr[-2000:])
    # Every stdout line must be protocol JSON; even one diagnostic fails.
    lines = [json.loads(line) for line in proc.stdout.splitlines()]
    return {line['id']: line for line in lines}


def _marks_files(root):
    return [os.path.join(d, 'test_marks.jsonl') for d, _, files in os.walk(root)
            if 'test_marks.jsonl' in files]


def main():
    init = {'jsonrpc': '2.0', 'id': 1, 'method': 'initialize', 'params': {
        'protocolVersion': '2025-06-18', 'capabilities': {},
        'clientInfo': {'name': 'offline-smoke', 'version': '1'}}}
    console = {'jsonrpc': '2.0', 'id': 3, 'method': 'tools/call', 'params': {
        'name': 'hoi4_console', 'arguments': {'commands': ['help']}}}
    status = {'jsonrpc': '2.0', 'id': 4, 'method': 'tools/call', 'params': {
        'name': 'hoi4_status', 'arguments': {'look': False}}}

    # The default session is testing: no FAIR/META rule refuses a test tool and
    # nothing marks the run.
    with tempfile.TemporaryDirectory(prefix='hoi4-stdio-smoke-') as root:
        full = {'jsonrpc': '2.0', 'id': 5, 'method': 'tools/list', 'params': {'profile': 'full'}}
        outside = {'jsonrpc': '2.0', 'id': 6, 'method': 'tools/call', 'params': {
            'name': 'hoi4_journal', 'arguments': {}}}
        directory = {'jsonrpc': '2.0', 'id': 7, 'method': 'tools/call', 'params': {
            'name': 'hoi4_status', 'arguments': {'tools': True, 'describe': ['hoi4_army']}}}
        results = _run(root, None, [init, {'jsonrpc': '2.0', 'id': 2, 'method': 'tools/list'},
                                    console, status, full, outside, directory])
        assert results[1]['result']['serverInfo']['name'] == 'hoi4-live-tools'
        # the testing profile is listed by default; the full catalogue on request
        listed = results[2]['result']['tools']
        names = {t['name'] for t in listed}
        assert {'hoi4_console', 'hoi4_logs', 'hoi4_screenshot', 'hoi4_status'} <= names, names
        assert 'hoi4_army' not in names
        assert len(json.dumps(listed, separators=(',', ':'))) < len(json.dumps(results[5]['result']['tools'],
                                                                                 separators=(',', ':')))
        assert len(results[5]['result']['tools']) >= 43
        # a tool outside the profile still runs by name (a tool answer, not an unknown-tool error)
        assert 'result' in results[6], results[6]
        found = results[7]['result']['structuredContent']
        assert found['described']['tools'][0]['name'] == 'hoi4_army', found
        assert 'hoi4_army' in sum(found['directory']['by_family'].values(), []), found
        answer = results[3]['result']['structuredContent']
        assert answer.get('error') != 'play_policy_refused', answer
        assert not (answer.get('run_mark') or {}).get('marked'), answer
        state = results[4]['result']['structuredContent']
        # hoi4_status needs a desktop (window lookup); a headless runner answers an error there
        if 'error' not in state:
            assert state['session_kind'] == 'testing', state
        assert not _marks_files(root)

    # In a campaign a test tool is allowed on request and marks the run as not clean.
    with tempfile.TemporaryDirectory(prefix='hoi4-stdio-smoke-') as root:
        results = _run(root, 'campaign', [init, console, status])
        answer = results[3]['result']['structuredContent']
        assert answer.get('error') != 'play_policy_refused', answer
        assert answer['run_mark']['marked'] is True
        assert answer['run_mark']['mark']['tool'] == 'hoi4_console'
        state = results[4]['result']['structuredContent']
        if 'error' not in state:
            assert state['session_kind'] == 'campaign' and state['clean_run'] is False, state
        files = _marks_files(root)
        assert len(files) == 1
        with open(files[0], encoding='utf-8') as handle:
            assert json.loads(handle.readline())['tool'] == 'hoi4_console'
    _native_profiles()
    print('stdio initialize, tools/list profiles, testing default and campaign run mark passed')


TESTING_BUDGET = 15000


def _native_profiles():
    """The native runtime's profiles, when a built binary is beside the checkout (skipped otherwise)."""
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    exe = 'hoi4-live-native' + ('.exe' if os.name == 'nt' else '')
    binary = next((p for p in (os.path.join(root, 'native', 'target', k, exe) for k in ('release', 'debug'))
                   if os.path.isfile(p)), None)
    if binary is None:
        print('native profiles skipped: no built hoi4-live-native')
        return
    sizes = {}
    for profile in ('testing', 'campaign', 'full'):
        out = subprocess.run([binary, '--list-tools', profile], capture_output=True, text=True, timeout=60)
        tools = json.loads(out.stdout)['tools']
        sizes[profile] = (len(tools), len(json.dumps(tools, separators=(',', ':'))))
    assert sizes['testing'][1] < TESTING_BUDGET, sizes
    assert sizes['testing'][1] < sizes['campaign'][1] < sizes['full'][1], sizes
    print('native profiles (tools, characters):', sizes)


if __name__ == '__main__':
    main()
