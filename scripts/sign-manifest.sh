#!/usr/bin/env bash
# Signs an update manifest: writes <latest.json>.sig (Ed25519, hex), which
# every Mira checks with the public key built into it (update.rs
# UPDATE_KEY) before trusting the manifest's downloads.
#
#   scripts/sign-manifest.sh dist/latest.json
#
# Key: ~/.config/mira-signing/update-ed25519.pem (keep a backup offline;
# a new key needs a release signed with the old one that ships the new key).
set -euo pipefail
KEY=${MIRA_UPDATE_KEY:-$HOME/.config/mira-signing/update-ed25519.pem}
[ -f "$KEY" ] || { echo "no signing key at $KEY" >&2; exit 1; }
for f in "$@"; do
  openssl pkeyutl -sign -inkey "$KEY" -rawin -in "$f" | xxd -p -c 256 > "$f.sig"
done
