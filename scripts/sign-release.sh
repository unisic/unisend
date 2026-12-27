#!/bin/bash
# Signs a published GitHub release for the desktop updater: downloads the release's files, writes
# their SHA256SUMS, signs it with minisign and uploads both. A desktop copy offers a release only
# when it carries its platform's file, SHA256SUMS and SHA256SUMS.minisig, so run this once every
# job of the release has uploaded its file (a release signed early lists only what was there).
#
# Usage: scripts/sign-release.sh <tag>
#
# Environment:
#   UNISEND_MINISIGN_KEY  the minisign secret key whose public half is `feed::KEY` in
#       src/backend/update/feed.rs; default ~/.config/unisend/minisign.key.
# Needs gh (signed in to the repository), minisign and sha256sum.
set -euo pipefail

tag=${1:?usage: scripts/sign-release.sh <tag>}
key=${UNISEND_MINISIGN_KEY:-$HOME/.config/unisend/minisign.key}
[ -f "$key" ] || { echo "no minisign key at $key" >&2; exit 1; }
for tool in gh minisign sha256sum; do
    command -v "$tool" >/dev/null || { echo "$tool is not installed" >&2; exit 1; }
done

work=$(mktemp -d "${TMPDIR:-$HOME/.cache}/unisend-sign.XXXXXX")
trap 'rm -rf "$work"' EXIT
cd "$(git rev-parse --show-toplevel)"
gh release download "$tag" --dir "$work" --pattern 'Unisend-*'
(cd "$work" && ls Unisend-* >/dev/null && sha256sum Unisend-* > SHA256SUMS)
# This signature is what every copy trusts: look at what is about to be vouched for.
cat "$work/SHA256SUMS"
read -rp "Sign these files for $tag? [y/N] " answer
[ "$answer" = y ] || { echo "not signed" >&2; exit 1; }
minisign -S -s "$key" -m "$work/SHA256SUMS" -t "Unisend $tag"
gh release upload "$tag" "$work/SHA256SUMS" "$work/SHA256SUMS.minisig" --clobber
