#!/usr/bin/env python3
"""produce_probe.py SOCK SECONDS [--every MS]: bed E7 for the module's producer and event ring (core/capture.h).

Creates an owner-only /hoi4e- ring, asks the module to produce into it (no capture segment, no wake semaphore: this
probe reads the ring itself every 2 ms), and after SECONDS prints one JSON summary: events by kind, game hours seen,
hours skipped (an EV_HOUR whose previous hour is not the last hour seen + 1), real ms between consecutive hours
(median, p95), the module's produce_stats (ticks, unsafe ticks, events) and lost ring entries. Reads only: the module
reads the date at its safe point and writes only into this probe's segment. Stops the producer and unlinks the ring.
"""
import json, mmap, os, statistics, struct, sys, time, _posixshmem
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from inproc_client import Channel

KIND = {1: 'hour', 2: 'day', 3: 'capture', 4: 'paused', 5: 'resumed', 6: 'speed'}
HEAD, EV = 32, 32


def main():
    sock, seconds = sys.argv[1], float(sys.argv[2])
    every = int(sys.argv[sys.argv.index('--every') + 1]) if '--every' in sys.argv else 5
    cap = 4096
    name = '/hoi4e-probe-%d' % os.getpid()
    fd = _posixshmem.shm_open(name, os.O_CREAT | os.O_EXCL | os.O_RDWR, mode=0o600)
    try:
        os.ftruncate(fd, HEAD + cap * EV)
        mm = mmap.mmap(fd, HEAD + cap * EV)
        os.close(fd)
        mm[0:HEAD] = struct.pack('<4I2Q', 0x31524548, 1, cap, 0, 0, 0)
        ch = Channel(sock)
        on = ch.call('produce', on=1, ring=name, every_ms=every)
        if not on.get('ok'):
            print(json.dumps({'ok': False, 'produce': on}))
            return 1
        seen, lost, events, nxt = {}, 0, [], 1
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            w = struct.unpack_from('<Q', mm, 16)[0]
            while nxt <= w:
                off = HEAD + (nxt % cap) * EV
                seq, kind, hour, a, b = struct.unpack_from('<QIiQQ', mm, off)
                if seq != nxt:
                    lost += 1
                else:
                    events.append((time.monotonic(), KIND.get(kind, kind), hour, a, b))
                    seen[KIND.get(kind, kind)] = seen.get(KIND.get(kind, kind), 0) + 1
                nxt += 1
            time.sleep(0.002)
        stats = ch.call('produce_stats')
        ch.call('produce', on=0)
        hours = [e for e in events if e[1] == 'hour']
        skipped = sum(1 for e in hours if e[2] - struct.unpack('<q', struct.pack('<Q', e[3]))[0] != 1)
        gaps = [(b[0] - a[0]) * 1000 for a, b in zip(hours, hours[1:])]
        q = lambda xs, p: sorted(xs)[min(len(xs) - 1, int(p * len(xs)))] if xs else None
        print(json.dumps({'ok': True, 'every_ms': every, 'seconds': seconds, 'events': seen, 'lost': lost,
                          'hours': len(hours), 'first_hour': hours[0][2] if hours else None,
                          'last_hour': hours[-1][2] if hours else None, 'skipped_hours': skipped,
                          'ms_per_hour': {'median': statistics.median(gaps) if gaps else None, 'p95': q(gaps, 0.95)},
                          'module': stats}, indent=1))
        return 0
    finally:
        _posixshmem.shm_unlink(name)


if __name__ == '__main__':
    sys.exit(main())
