#!/usr/bin/env python3
"""Adds the MOTION PROBE test to a checkout's layout_preview_test.dart (before the first testWidgets)."""
import sys, pathlib
p = pathlib.Path(sys.argv[1]) / 'mobile/test/layout_preview_test.dart'
s = p.read_text()
if 'MOTION PROBE' in s:
    a = s.index("  // MOTION PROBE"); b = s.index("  testWidgets(", s.index("testWidgets('MOTION PROBE'") + 10)
    s = s[:a] + s[b:]
probe = (pathlib.Path(__file__).parent / 'scenarios.dart.txt').read_text()
i = s.index("  testWidgets(")
p.write_text(s[:i] + probe + s[i:])
