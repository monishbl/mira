#!/usr/bin/env python3
"""Compare transition recordings from two builds (frame dirs from MOTION PROBE).
ImageMagick only (no Python packages).

  compare.py A_DIR B_DIR OUT_DIR LABEL_A LABEL_B

For each scenario present in both, writes OUT_DIR/<scenario>.png:
  - filmstrips (every 2nd frame) for A and B
  - onion skins: all frames combined, later frames brighter (shows the path)
  - a timeline chart of per-frame change (motion energy): a smooth hump is a
    clean move; a spike is a pop/snap/flash; a late bump is a jump at the end
and prints settle frames and glitch suspects.
"""
import pathlib, subprocess, sys, tempfile

TW = 360


def sh(*a):
    return subprocess.run(a, capture_output=True, text=True)


def thumbs(d, tmp, tag):
    fs = sorted(pathlib.Path(d).glob('*.png'))
    out = []
    for i, f in enumerate(fs):
        t = tmp / f'{tag}-{i:03d}.png'
        sh('magick', str(f), '-resize', f'{TW}x', str(t))
        out.append(t)
    return out


def energy(fs):
    e = [0.0]
    for a, b in zip(fs, fs[1:]):
        r = sh('magick', 'compare', '-metric', 'MAE', str(a), str(b), 'null:')
        try:
            e.append(float(r.stderr.split('(')[1].split(')')[0]) * 100)
        except Exception:
            e.append(0.0)
    return e


def onion(fs, out):
    n = len(fs)
    args = ['magick']
    for i, f in enumerate(fs):
        w = 25 + int(75 * i / max(1, n - 1))
        args += ['(', str(f), '-evaluate', 'multiply', f'{w / 100:.2f}', ')']
    args += ['-background', 'black', '-compose', 'lighten', '-flatten', str(out)]
    sh(*args)


def timeline(fa, fb, la, lb, out, per=8):
    """Every frame (30 fps), A and B rows interleaved so the same instant
    lines up vertically; frame numbers on each."""
    n = max(len(fa), len(fb))
    rows = []
    for c in range(0, n, per):
        for fs, lab, col in ((fa, la, '#ff9f0a'), (fb, lb, '#2ee6ff')):
            cells = []
            for i in range(c, c + per):
                if i < len(fs):
                    cells += ['(', str(fs[i]), '-fill', col, '-undercolor', '#000a', '-pointsize', '14', '-gravity', 'northwest', '-annotate', '+3+2', f'{lab} {i}', ')']
                else:
                    cells += ['(', '-size', f'{TW}x{int(TW*412/915)}', 'xc:#111', ')']
            r = out.parent / f'row{c}-{lab}.png'
            sh('magick', *cells, '-bordercolor', col, '-border', '1', '+append', str(r))
            rows.append(str(r))
        sp = out.parent / f'sp{c}.png'
        sh('magick', '-size', '10x8', 'xc:black', str(sp))
        rows.append(str(sp))
    sh('magick', *rows, '-background', 'black', '-append', str(out))


def chart(series, colors, labels, out, title, w=900, h=220):
    top = max(max(s) for s in series) or 1
    n = max(len(s) for s in series)
    draw = []
    for s, c in zip(series, colors):
        pts = ' '.join(f'{40 + i * (w - 60) / max(1, n - 1):.1f},{h - 20 - (v / top) * (h - 50):.1f}' for i, v in enumerate(s))
        draw += ['-stroke', c, '-strokewidth', '2', '-fill', 'none', '-draw', f'polyline {pts}']
    txt = ['-fill', '#ccc', '-stroke', 'none', '-pointsize', '13', '-annotate', '+8+16', title]
    for i, (l, c) in enumerate(zip(labels, colors)):
        txt += ['-fill', c, '-annotate', f'+{w - 230}+{16 + 15 * i}', l]
    txt += ['-fill', '#777', '-annotate', f'+8+{h - 5}', 'frames at 30 fps →']
    sh('magick', '-size', f'{w}x{h}', 'xc:#121214', *draw, *txt, str(out))


def suspects(e):
    out = []
    for i in range(1, len(e)):
        nb = [e[j] for j in (i - 2, i - 1, i + 1, i + 2) if 0 < j < len(e)]
        base = sorted(nb)[len(nb) // 2] if nb else 0
        if e[i] > 3 * base + 0.3 and e[i] > 1.0:
            out.append((i, round(e[i], 1)))
    return out


def settle(e):
    for i in range(len(e) - 1, -1, -1):
        if e[i] > 0.15:
            return i
    return 0


def main():
    a, b, out = map(pathlib.Path, sys.argv[1:4])
    la, lb = (sys.argv[4:6] + ['A', 'B'])[:2] if len(sys.argv) > 5 else ('A', 'B')
    out.mkdir(parents=True, exist_ok=True)
    scen = sorted({p.name for p in a.iterdir() if p.is_dir()} & {p.name for p in b.iterdir() if p.is_dir()})
    print(f"{'scenario':20} frames {la}/{lb}  settled at {la}/{lb}   glitch suspects {la} | {lb}")
    with tempfile.TemporaryDirectory() as td:
        tmp = pathlib.Path(td)
        for sc in scen:
            fa, fb = thumbs(a / sc, tmp, sc + 'A'), thumbs(b / sc, tmp, sc + 'B')
            ea, eb = energy(fa), energy(fb)
            print(f"{sc:20} {len(fa):>3}/{len(fb):<3}       {settle(ea):>3}/{settle(eb):<3}        {suspects(ea)} | {suspects(eb)}")
            timeline(fa, fb, la, lb, tmp / 'tl.png')
            onion(fa, tmp / 'oa.png'); onion(fb, tmp / 'ob.png')
            chart([ea, eb], ['#ff9f0a', '#2ee6ff'], [f'{la}: change per frame', f'{lb}: change per frame'], tmp / 'c.png', f'{sc}: motion energy — smooth hump = clean, spike = pop')
            sh('magick',
               '(', '-size', '900x26', 'xc:black', '-fill', '#ddd', '-pointsize', '16', '-annotate', '+6+19', f'{sc} — full timeline, every frame at 30 fps ({la} orange / {lb} blue)', ')', str(tmp / 'tl.png'),
               '(', '-size', '900x26', 'xc:black', '-fill', '#ddd', '-pointsize', '16', '-annotate', '+6+19', f'onion skins: {la} (left) | {lb} (right)', ')',
               '(', str(tmp / 'oa.png'), str(tmp / 'ob.png'), '+append', ')',
               str(tmp / 'c.png'),
               '-background', 'black', '-append', str(out / f'{sc}.png'))


if __name__ == '__main__':
    main()
