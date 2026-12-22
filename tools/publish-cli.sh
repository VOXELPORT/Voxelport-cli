#!/usr/bin/env bash
# Publishes the terminal app to https://cli.voxelport.in (Oracle server).
# Usage (Git Bash, from the repo root):  bash tools/publish-cli.sh <folder with the three builds>
set -euo pipefail

# The terminal app is closed: nothing is published any more. https://cli.voxelport.in says so.
echo "The terminal app is closed; nothing was published." >&2
exit 1

BUILDS="${1:?usage: publish-cli.sh <folder with the three builds>}"
HOST="${DEPLOY_HOST:-ubuntu@130.210.98.44}"
KEY="${DEPLOY_KEY:-$HOME/.ssh/oracle-voxelport.key}"
DIR=/srv/voxelport-cli
SITE="$(cd "$(dirname "$0")/cli-site" && pwd)"
FILES=(voxelport-tui.exe voxelport-tui-linux-x64 voxelport-tui-linux-arm64)

for f in "${FILES[@]}"; do [ -s "$BUILDS/$f" ] || { echo "missing build: $f" >&2; exit 1; }; done
(cd "$BUILDS" && sha256sum "${FILES[@]}" | sed 's/ \*/  /') > "$SITE/SHA256SUMS"
# The version `vp update` and the app's update check compare against.
grep -m1 '^version = ' "$(dirname "$0")/../crates/voxelport-tui/Cargo.toml" | cut -d'"' -f2 > "$SITE/version.txt"
grep -Eq '^[0-9]+(\.[0-9]+){1,3}$' "$SITE/version.txt" || { echo "could not read the version" >&2; exit 1; }
trap 'rm -f -- "$SITE/SHA256SUMS" "$SITE/version.txt"' EXIT

# Uploaded under temporary names, then renamed, so nobody downloads half a file.
for f in "${FILES[@]}"; do scp -i "$KEY" -q "$BUILDS/$f" "$HOST:$DIR/$f.new"; done
for f in install.sh install.ps1 index.html SHA256SUMS version.txt; do
  tr -d '\r' < "$SITE/$f" | ssh -i "$KEY" "$HOST" "cat > $DIR/$f.new"
done
ssh -i "$KEY" "$HOST" "cd $DIR && for f in ${FILES[*]} install.sh install.ps1 index.html SHA256SUMS; do chmod 644 \$f.new && mv \$f.new \$f; done"
# Cloudflare can serve the old file for a few seconds. Wait until every build is really live, and only then
# publish version.txt, so no app is told about a version it would download the old file for.
for f in "${FILES[@]}"; do
  want="$(sha256sum "$BUILDS/$f" | cut -d' ' -f1 | tr -d '\\')"  # Git Bash prints a leading backslash for Windows paths
  for try in $(seq 1 30); do
    got="$(curl -fsSL "https://cli.voxelport.in/$f?check=$try" | sha256sum | cut -d' ' -f1)"
    [ "$want" = "$got" ] && break
    [ "$try" = 30 ] && { echo "$f on the site does not match; version.txt was not published" >&2; exit 1; }
    sleep 2
  done
  echo "published $f ${want:0:12}"
done
ssh -i "$KEY" "$HOST" "cd $DIR && chmod 644 version.txt.new && mv version.txt.new version.txt"
echo "version.txt: $(curl -fsSL https://cli.voxelport.in/version.txt)"
