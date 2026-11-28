#!/usr/bin/env python3
"""Device clips → per-scenario sheets: every frame of the motion (trimmed to
the moving part), frame numbers, change-per-frame chart, glitch suspects.
  sheet.py FRAMES_DIR OUT_DIR"""
import pathlib, sys, tempfile
sys.path.insert(0, str(pathlib.Path(__file__).parent))
from compare import thumbs, energy, chart, suspects, sh, TW

def main():
    src, out = map(pathlib.Path, sys.argv[1:3]); out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as td:
        tmp = pathlib.Path(td)
        for d in sorted(p for p in src.iterdir() if p.is_dir()):
            fs = thumbs(d, tmp, d.name)
            e = energy(fs)
            moving = [i for i, v in enumerate(e) if v > 0.25]
            if not moving:
                print(f'{d.name}: no motion'); continue
            a, b = max(0, moving[0] - 2), min(len(fs), moving[-1] + 4)
            fs, e = fs[a:b], e[a:b]
            print(f'{d.name:20} motion frames {a}-{b} ({(b-a)/30:.2f}s)  suspects {[(i+a, v) for i, v in suspects(e)]}')
            cells = []
            for i, f in enumerate(fs):
                cells += ['(', str(f), '-fill', '#2ee6ff', '-undercolor', '#000a', '-pointsize', '14', '-gravity', 'northwest', '-annotate', '+3+2', f'{i + a}  Δ{e[i]:.1f}', ')']
            sh('magick', 'montage', *[x for x in cells if False] or [str(f) for f in fs], '-tile', '6x', '-geometry', '+2+2', '-background', '#222', str(tmp / 'm.png'))
            # numbered version
            lab = []
            for i, f in enumerate(fs):
                t = tmp / f'n{i:03d}.png'
                sh('magick', str(f), '-fill', '#2ee6ff', '-undercolor', '#000a', '-pointsize', '15', '-gravity', 'northwest', '-annotate', '+3+2', f'#{i + a}  Δ{e[i]:.1f}', str(t))
                lab.append(str(t))
            sh('magick', 'montage', *lab, '-tile', '6x', '-geometry', '+2+2', '-background', '#222', str(tmp / 'm.png'))
            chart([e], ['#2ee6ff'], ['change per frame'], tmp / 'c.png', f'{d.name} on the phone: motion energy (spike = pop)')
            sh('magick', str(tmp / 'm.png'), str(tmp / 'c.png'), '-background', 'black', '-append', str(out / f'{d.name}.png'))

main()
