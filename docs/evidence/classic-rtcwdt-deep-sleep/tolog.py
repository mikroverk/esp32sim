#!/usr/bin/env python3
# Converts a `by flash/reset --capture --json` result into "seconds-since-reset text" lines.
import json, sys
d = json.load(open(sys.argv[1]))
entries = d['capture']['log']['entries']
t0 = next(e['us'] for e in entries if e['kind'] == 'marker' and e['marker'] == 'reset')
for e in entries:
    if e['kind'] == 'line' and e['text']:
        print(f"{(e['us'] - t0) / 1e6:7.3f} {e['text']}")
