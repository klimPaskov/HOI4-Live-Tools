#!/usr/bin/env python3
"""hello_fields.py: the module's hello against the runtime's required list (native/src/launch/macos/hello_fields.txt).

  hello_fields.py                 static: every required path's last key is emitted by the hello builders
                                  (macos/module.c be_hello, core/ipc.c) with all its parents
  hello_fields.py --hello FILE    live step 0: a captured hello reply (JSON, e.g. inproc_client.py SOCK hello > FILE)
                                  carries every required path (non-null)
Exit 1 on any missing field."""
import json, os, re, sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)


def required():
    with open(os.path.join(os.path.dirname(ROOT), 'native', 'src', 'launch', 'macos', 'hello_fields.txt')) as f:
        return [l.strip() for l in f if l.strip() and not l.startswith('#')]


def builders():
    src = open(os.path.join(ROOT, 'macos', 'module.c')).read()
    m = re.search(r'static int be_hello\(.*?\n}\n', src, re.S)
    ipc = open(os.path.join(ROOT, 'core', 'ipc.c')).read()
    return (m.group(0) if m else '') + ipc


def static_check():
    text = builders()
    missing = [p for p in required() if not all('\\"%s\\":' % k in text for k in p.split('.'))]
    return missing


def live_check(path):
    hello = json.load(open(path))
    missing = []
    for p in required():
        v = hello
        for k in p.split('.'):
            v = v.get(k) if isinstance(v, dict) else None
        if v is None:
            missing.append(p)
    return missing


def selftest():
    # a builder without the stage2 block misses exactly that path
    assert all('\\"%s\\":' % k in '\\"ok\\":' for k in ['ok'])
    assert not all('\\"%s\\":' % k in '\\"common\\":' for k in 'stage2.common.handle_off'.split('.'))


if __name__ == '__main__':
    selftest()
    if len(sys.argv) == 3 and sys.argv[1] == '--hello':
        miss = live_check(sys.argv[2])
    else:
        miss = static_check()
    if miss:
        print('HELLO-FIELDS FAIL: missing ' + ', '.join(miss))
        sys.exit(1)
    print('HELLO-FIELDS OK (%d required)' % len(required()))
