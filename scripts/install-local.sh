#!/usr/bin/env bash
# Builds a release and installs it on this PC:
#   - publishes it to ~/.local/share/mira/release (latest.json + files), and
#     points mirad's update URL there, so Admin → Update phones offers the
#     new app to connected phones (they install it with one tap);
#   - installs mirad to ~/.local/bin and runs it as a systemd user service
#     (starts with the desktop, restarts if it crashes).
# Run it again after changes: same steps, the service restarts. Options go
# to build-release.sh (--host: skip the container, faster the first time).
set -euo pipefail
cd "$(dirname "$0")/.."
scripts/build-release.sh "$@"

REL="$HOME/.local/share/mira/release"
mkdir -p "$REL" "$HOME/.local/bin"
cp dist/latest.json dist/latest.json.sig dist/mirad dist/app-*-release.apk dist/SHA256SUMS "$REL/"

# A hand-started mirad (from the repo) would hold the ports: stop it.
for pid in $(pgrep -x mirad); do
  exe=$(readlink -f "/proc/$pid/exe" 2>/dev/null || true)
  case "$exe" in "$HOME/.local/bin/mirad") ;; *) kill "$pid" ;; esac
done

# Swap the binary (rename over it: safe while the old one runs).
install -m 755 dist/mirad "$HOME/.local/bin/mirad.new"
mv -f "$HOME/.local/bin/mirad.new" "$HOME/.local/bin/mirad"

"$HOME/.local/bin/mirad" autostart on
systemctl --user restart mirad.service
sleep 2
systemctl --user --no-pager --lines=0 status mirad.service | head -3

# Update URL → the local release (the daemon applies config changes live).
auth="Authorization: Bearer $(cat ~/.config/mira/admin.token)"
for _ in $(seq 20); do curl -sf -H "$auth" localhost:7700/api/config >/dev/null && break; sleep 0.5; done
curl -sf -H "$auth" localhost:7700/api/config | python3 -c "
import json, sys, os
c = json.load(sys.stdin)
c['update_url'] = 'file://' + os.path.expanduser('~/.local/share/mira/release/latest.json')
json.dump(c, open('/dev/stdout', 'w'))" |
  curl -sf -X PUT localhost:7700/api/config -H "$auth" -H 'content-type: application/json' --data-binary @- >/dev/null
echo "Installed $(grep -m1 '^version' Cargo.toml | cut -d'"' -f2). Phones: Admin → Update phones."
