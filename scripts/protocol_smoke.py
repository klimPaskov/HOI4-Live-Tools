"""Offline stdio startup smoke: native permissions and a game are not needed."""
import json
import os
import subprocess
import sys
import tempfile


def _run(root, mode, messages):
    env = dict(os.environ, HOI4_LIVE_ARTIFACTS=root, HOI4_LIVE_GAME_DIR=root,
               HOI4_LIVE_USER_DIR=root, HOI4_LIVE_CONFIG=os.path.join(root, 'missing.json'))
    env.pop('HOI4_TEST_MODE', None)
    env.pop('HOI4_LIVE_MODE', None)
    env.pop('HOI4_LIVE_PLAY_MODE', None)
    if mode == 'test':
        env['HOI4_TEST_MODE'] = '1'
    elif mode == 'campaign':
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

    # PLAY refuses a test tool before any input, even on a desktop with a running game.
    with tempfile.TemporaryDirectory(prefix='hoi4-stdio-smoke-') as root:
        results = _run(root, None, [init, {'jsonrpc': '2.0', 'id': 2, 'method': 'tools/list'},
                                    console, status])
        assert results[1]['result']['serverInfo']['name'] == 'hoi4-live-tools'
        assert len(results[2]['result']['tools']) >= 43
        answer = results[3]['result']['structuredContent']
        assert answer.get('error') == 'test_mode_required', answer
        assert not (answer.get('run_mark') or {}).get('marked'), answer
        state = results[4]['result']['structuredContent']
        # hoi4_status needs a desktop (window lookup); a headless runner answers an error there
        if 'error' not in state:
            assert (state['mode'], state['session_kind']) == ('play', 'play'), state
        assert not _marks_files(root)

    # Explicit testing can use test tools. Do not send a console command in this mode.
    with tempfile.TemporaryDirectory(prefix='hoi4-stdio-smoke-') as root:
        results = _run(root, 'test', [init, status])
        state = results[4]['result']['structuredContent']
        if 'error' not in state:
            assert (state['mode'], state['session_kind']) == ('test', 'testing'), state
        assert not _marks_files(root)

    # In a campaign every test tool is refused before anything is sent, and the run stays clean.
    with tempfile.TemporaryDirectory(prefix='hoi4-stdio-smoke-') as root:
        results = _run(root, 'campaign', [init, console, status])
        answer = results[3]['result']['structuredContent']
        assert answer.get('error') == 'test_tool_not_in_campaign', answer
        assert not (answer.get('run_mark') or {}).get('marked'), answer
        state = results[4]['result']['structuredContent']
        if 'error' not in state:
            assert state['session_kind'] == 'campaign' and state['clean_run'] is not False, state
        assert not _marks_files(root)
    print('stdio initialize, tools/list, PLAY default, explicit testing and campaign test-tool refusal passed')


if __name__ == '__main__':
    main()
