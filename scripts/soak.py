#!/usr/bin/env python3
"""Soak test: watch mirad and the phone for hours, then summarize.

    scripts/soak.py [hours=10] [interval_s=300]

Every interval: mirad's memory (RSS), CPU time, open files, pid (restarts).
At the end, from mirad's journal over the same window: the phone's vitals
(battery, charging, app memory, link path), link drops/reconnects, USB
plug events, warnings and errors. Writes
~/.local/share/mira/soak/<start>.csv and <start>-summary.txt.
"""
import datetime as dt
import json
import os
import re
import subprocess
import sys
import time

hours = float(sys.argv[1]) if len(sys.argv) > 1 else 10
every = int(sys.argv[2]) if len(sys.argv) > 2 else 300
out = os.path.expanduser("~/.local/share/mira/soak")
os.makedirs(out, exist_ok=True)
start = dt.datetime.now()
tag = start.strftime("%Y%m%d-%H%M")
csv = open(f"{out}/{tag}.csv", "w")
csv.write("time,pid,rss_mb,cpu_s,fds\n")
TICK = os.sysconf("SC_CLK_TCK")


def mirad():
    try:
        pid = subprocess.run(["pgrep", "-x", "mirad"], capture_output=True, text=True).stdout.split()[0]
    except IndexError:
        return None
    try:
        status = open(f"/proc/{pid}/status").read()
        rss = int(re.search(r"VmRSS:\s+(\d+)", status).group(1)) / 1024
        f = open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()
        cpu = (int(f[11]) + int(f[12])) / TICK
        fds = len(os.listdir(f"/proc/{pid}/fd"))
        return pid, rss, cpu, fds
    except (OSError, AttributeError):
        return None


samples = []
end = start + dt.timedelta(hours=hours)
while dt.datetime.now() < end:
    m = mirad()
    now = dt.datetime.now().strftime("%H:%M")
    if m:
        samples.append((now, *m))
        csv.write(f"{now},{m[0]},{m[1]:.1f},{m[2]:.1f},{m[3]}\n")
    else:
        samples.append((now, None, None, None, None))
        csv.write(f"{now},,,,\n")
    csv.flush()
    time.sleep(min(every, max(1, (end - dt.datetime.now()).total_seconds())))

# ---- summary --------------------------------------------------------------------------
log = subprocess.run(
    ["journalctl", "--user", "-u", "mirad", "--since", start.strftime("%Y-%m-%d %H:%M:%S"), "-o", "cat", "--no-pager"],
    capture_output=True, text=True,
).stdout
plain = re.sub(r"\x1b\[[0-9;]*m", "", log)
lines = plain.splitlines()

vitals = []
for l in lines:
    if "phone vitals" in l:
        kv = dict(re.findall(r'(\w+)=("[^"]*"|\S+)', l))
        vitals.append((l[11:16], kv.get("battery"), kv.get("charging"), kv.get("rss_mb"), kv.get("path", "").strip('"')))


def count(p):
    return sum(1 for l in lines if p in l)


ok = [s for s in samples if s[1]]
pids = sorted({s[1] for s in ok})
r = [f"Mira soak {start:%Y-%m-%d %H:%M} → {dt.datetime.now():%H:%M} ({hours:g} h, every {every}s)", ""]
r.append("PC daemon (mirad)")
if ok:
    rss = [s[2] for s in ok]
    r.append(f"  memory: {rss[0]:.0f} MB → {rss[-1]:.0f} MB (max {max(rss):.0f})")
    cpu = ok[-1][3] - ok[0][3] if len(pids) == 1 else None
    if cpu is not None:
        r.append(f"  CPU: {cpu:.0f} s over the run ({100 * cpu / max(1, hours * 3600):.2f}% of one core)")
    r.append(f"  open files: {ok[0][4]} → {ok[-1][4]} (max {max(s[4] for s in ok)})")
r.append(f"  restarts: {len(pids) - 1}   samples missing mirad: {len(samples) - len(ok)}")
r.append("")
r.append("Phone")
if vitals:
    b = [(v[0], int(v[1]), v[2] == "true") for v in vitals if v[1] and v[1] != "-1"]
    if b:
        r.append(f"  battery: {b[0][1]}% → {b[-1][1]}%  (charging in {sum(x[2] for x in b)}/{len(b)} reports)")
        # Drain per hour over stretches not charging.
        drain, secs = 0, 0
        for (t0, b0, c0), (t1, b1, c1) in zip(b, b[1:]):
            if not c0 and not c1 and b1 <= b0:
                h0, m0 = map(int, t0.split(":"))
                h1, m1 = map(int, t1.split(":"))
                d = ((h1 * 60 + m1) - (h0 * 60 + m0)) % 1440
                drain += b0 - b1
                secs += d * 60
        if secs:
            r.append(f"  drain while unplugged: {drain}% over {secs / 3600:.1f} h = {3600 * drain / secs:.1f}%/h")
    mem = [int(v[3]) for v in vitals if v[3]]
    if mem:
        r.append(f"  app memory: {mem[0]} MB → {mem[-1]} MB (max {max(mem)})")
    paths = {}
    for v in vitals:
        paths[v[4]] = paths.get(v[4], 0) + 1
    r.append(f"  link path in reports: {json.dumps(paths)}  ({len(vitals)} reports)")
else:
    r.append("  no vitals reported (old app, or never connected)")
r.append("")
r.append("Link")
r.append(f"  paths dropped: {count('path down')}   came back: {count('path up')}")
r.append(f"  new sessions (app restarted / gave up): {count('new session')}   sessions resumed: {count('resumed into session')}")
r.append(f"  USB accessory links: {count('USB link ready (accessory')}   ended: {count('USB accessory link ended')}")
r.append(f"  sessions expired (no path for 60 s): {count('session expired') + count('session ended')}")
warns = [l for l in lines if " WARN " in l or " ERROR " in l]
r.append("")
r.append(f"Warnings/errors: {len(warns)}")
kinds = {}
for w in warns:
    k = re.sub(r"\d", "#", w.split(":", 1)[-1])[:90]
    kinds[k] = kinds.get(k, 0) + 1
for k, n in sorted(kinds.items(), key=lambda x: -x[1])[:12]:
    r.append(f"  {n:4d}× {k.strip()}")
text = "\n".join(r) + "\n"
open(f"{out}/{tag}-summary.txt", "w").write(text)
print(text)
print(f"(details: {out}/{tag}.csv)")
