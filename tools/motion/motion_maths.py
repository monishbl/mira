#!/usr/bin/env python3
"""The maths of a transition, from MOTION PROBE's per-frame text boxes.

  numbers.py MOTION_DIR [OUT_DIR]

For every piece of text that is on screen through a scenario, follows its
centre (x, y) and height (≈ font size) frame by frame and checks:
  - reversal: it moves one way, then back (wobble / overshoot)
  - jerk: its speed changes abruptly (a kink in the path: a phase starting
    or stopping, a hand-over between two layouts)
  - end jump: the last step into the final layout is bigger than the steps
    before it (it lands somewhere else, then snaps)
  - stepping: the size changes in stairs (whole-pixel font sizes) instead
    of continuously
  - out of sync: pieces that move together arrive at different times
    (progress curves of the same scenario disagree)
Writes OUT_DIR/<scenario>-progress.png (progress 0→1 per piece over time).
"""
import json, pathlib, statistics, subprocess, sys


def load(d):
    frames = []
    for f in sorted(pathlib.Path(d).glob('*.json')):
        items = json.loads(f.read_text())
        by, dup = {}, set()
        for it in items:  # a text shown more than once (icons in chips…) can't be followed
            if it['t'] in by:
                dup.add(it['t'])
            by[it['t']] = it
        frames.append({t: v for t, v in by.items() if t not in dup})
    return frames


def series(frames, label):
    out = []
    for fr in frames:
        it = fr.get(label)
        out.append(None if it is None else (it['x'] + it['w'] / 2, it['y'] + it['h'] / 2, it['h']))
    return out


def diffs(v):
    return [b - a for a, b in zip(v, v[1:])]


def analyse(name, frames):
    n = len(frames)
    labels = {}
    for fr in frames:
        for t in fr:
            labels[t] = labels.get(t, 0) + 1
    keep = [t for t, c in labels.items() if c >= 0.7 * n and len(t) <= 40]
    report, curves = [], []
    for t in keep:
        s = series(frames, t)
        pts = [p for p in s if p is not None]
        if len(pts) < 6:
            continue
        xs, ys, hs = [p[0] for p in pts], [p[1] for p in pts], [p[2] for p in pts]
        travel = abs(xs[-1] - xs[0]) + abs(ys[-1] - ys[0]) + abs(hs[-1] - hs[0])
        if travel < 4:
            continue
        issues = []
        for axis, v in (('x', xs), ('y', ys), ('size', hs)):
            d = diffs(v)
            big = [abs(x) for x in d if abs(x) > 0.5]
            if not big:
                continue
            # reversal
            for i in range(1, len(d)):
                if d[i - 1] * d[i] < 0 and min(abs(d[i - 1]), abs(d[i])) > 1.0:
                    issues.append(f'{axis} reverses at frame {i}')
                    break
            # jerk
            a = diffs(d)
            med = statistics.median([abs(x) for x in a]) if a else 0
            for i, x in enumerate(a):
                if i < 2:
                    continue  # setting off from rest is meant to accelerate
                if abs(x) > max(4 * med, 3.0) and abs(x) > 0.25 * max(big):
                    issues.append(f'{axis} kink at frame {i + 1} (Δv {x:+.1f}px)')
                    break
            # end jump
            moving = [i for i, x in enumerate(d) if abs(x) > 0.5]
            if len(moving) >= 3:
                last = moving[-1]
                prev = [abs(d[j]) for j in moving[-4:-1]]
                if abs(d[last]) > 3 * max(prev) and abs(d[last]) > 2:
                    issues.append(f'{axis} end jump {d[last]:+.1f}px at frame {last + 1}')
        # stepping size: size changes in stairs while it is growing
        dh = diffs(hs)
        grow = [x for x in dh if abs(x) > 0.01]
        flat = sum(1 for i in range(1, len(dh) - 1) if abs(dh[i]) < 0.01 and abs(dh[i - 1]) > 0.5 and abs(dh[i + 1]) > 0.5)
        if flat >= 2:
            issues.append(f'size moves in steps ({flat} stalls while growing)')
        # progress 0→1 for sync comparison (by vertical centre, else x)
        v = ys if abs(ys[-1] - ys[0]) >= abs(xs[-1] - xs[0]) else xs
        span = v[-1] - v[0]
        if abs(span) > 4:
            curves.append((t, [(p - v[0]) / span for p in v]))
        report.append((t, round(travel), issues))
    # sync: half-way frame of each piece
    halves = []
    for t, c in curves:
        h = next((i for i, p in enumerate(c) if p >= 0.5), None)
        if h is not None:
            halves.append((h, t))
    sync = ''
    if len(halves) >= 2:
        lo, hi = min(halves), max(halves)
        if hi[0] - lo[0] >= 3:
            sync = f'out of sync: "{lo[1]}" is half-way at frame {lo[0]}, "{hi[1]}" at frame {hi[0]}'
    return report, curves, sync


def chart(curves, out, title, w=900, h=260):
    cols = ['#ff9f0a', '#2ee6ff', '#30d158', '#ff375f', '#bf5af2', '#ffd60a', '#64d2ff', '#ffffff']
    n = max(len(c) for _, c in curves)
    args = ['magick', '-size', f'{w}x{h}', 'xc:#121214']
    for i, (t, c) in enumerate(curves[:8]):
        pts = ' '.join(f'{40 + j * (w - 60) / max(1, n - 1):.1f},{h - 25 - max(-0.2, min(1.2, p)) * (h - 60):.1f}' for j, p in enumerate(c))
        args += ['-stroke', cols[i], '-strokewidth', '2', '-fill', 'none', '-draw', f'polyline {pts}',
                 '-stroke', 'none', '-fill', cols[i], '-pointsize', '12', '-annotate', f'+{w - 260}+{18 + 14 * i}', t[:30]]
    args += ['-fill', '#ccc', '-pointsize', '13', '-annotate', '+8+16', title, '-fill', '#666', '-annotate', f'+8+{h - 6}', 'frames (30 fps) → ; 0 = start, 1 = end']
    subprocess.run(args + [str(out)])


def main():
    src = pathlib.Path(sys.argv[1])
    out = pathlib.Path(sys.argv[2]) if len(sys.argv) > 2 else None
    if out:
        out.mkdir(parents=True, exist_ok=True)
    for d in sorted(p for p in src.iterdir() if p.is_dir()):
        frames = load(d)
        if not frames:
            continue
        report, curves, sync = analyse(d.name, frames)
        print(f'\n== {d.name} ({len(frames)} frames)')
        for t, travel, issues in report:
            print(f'  {t[:28]:28} travel {travel:>4}px  ' + ('; '.join(issues) if issues else 'clean'))
        if sync:
            print('  ' + sync)
        if out and curves:
            chart(curves, out / f'{d.name}-progress.png', f'{d.name}: progress of each piece (should be one smooth family of curves)')


if __name__ == '__main__':
    main()
