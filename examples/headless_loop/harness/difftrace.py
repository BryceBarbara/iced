"""Diff a windowed trace against its sim replay, wake by wake.

Normalized away, and each counted: wake times; the windowed `E .. KeyboardInput`
line (the sim injects the converted event instead, so its wake reads `inject`);
whole wakes the sim refused (unconstructible events, e.g. ScaleFactorChanged).
Everything else -- every view, relayout, batch, update, draw, present, input
and wake cause -- must match line for line."""
import sys
from collections import Counter

def wakes(path, windowed):
    out, cur, dropped = [], None, Counter()
    for line in open(path):
        w = line.split()
        if w[0] == 'W':
            cur = ['W ' + ('window' if w[1] == 'inject' else w[1])]
            out.append(cur)
            continue
        if windowed and w[0] == 'E' and w[2] == 'KeyboardInput':
            dropped['E KeyboardInput'] += 1
            continue
        cur.append(line.strip())
    if windowed:
        kept = []
        for wake in out:
            if any(l.startswith('E ') and ' ScaleFactorChanged' in l for l in wake):
                dropped['wake ScaleFactorChanged (sim refuses)'] += 1
                continue
            kept.append(wake)
        out = kept
    return out, dropped

win, dropped = wakes(sys.argv[1], True)
sim, _ = wakes(sys.argv[2], False)
print('windowed wakes', len(win), 'sim wakes', len(sim), 'normalized away:', dict(dropped))

kinds = 'VLBUDPI'
tot_w = Counter(l[0] for w in win for l in w[1:])
tot_s = Counter(l[0] for w in sim for l in w[1:])
print('totals windowed', {k: tot_w[k] for k in kinds})
print('totals sim     ', {k: tot_s[k] for k in kinds})

bad = [i for i, (a, b) in enumerate(zip(win, sim)) if a != b]
print('wakes compared', min(len(win), len(sim)), 'differing', len(bad))
count_bad = [i for i, (a, b) in enumerate(zip(win, sim))
             if Counter(l[0] for l in a) != Counter(l[0] for l in b)]
print('wakes whose view/draw/... counts differ', len(count_bad))
for i in bad[:6]:
    print('--- wake', i)
    print('  windowed:', win[i])
    print('  sim     :', sim[i])
