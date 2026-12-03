import sys
# Runs of consecutive `resume` wakes with nothing drawn between: start, end, count, what ended it.
runs, cur, last = [], None, None
for line in open(sys.argv[1]):
    w = line.split()
    if w[0] == 'W':
        t = int(w[2])
        if w[1] == 'resume':
            if cur is None: cur = [t, t, 0]
            cur[1] = t; cur[2] += 1
        elif w[1] not in ('about_to_wait',):
            if cur and cur[2] > 5: runs.append((cur[0], cur[1], cur[2], w[1]))
            cur = None
    elif w[0] in ('D', 'V', 'U') and cur:
        if cur[2] > 5: runs.append((cur[0], cur[1], cur[2], w[0]))
        cur = None
print(len(runs), 'spin runs (>5 resumes with no draw)')
for r in runs[:12]:
    print('  %8.3fs .. %8.3fs  %6d resumes  %.0f ms  ended by %s' % (r[0]/1e6, r[1]/1e6, r[2], (r[1]-r[0])/1e3, r[3]))
print('total spin resumes', sum(r[2] for r in runs))
