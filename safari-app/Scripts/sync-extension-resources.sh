#!/bin/zsh
# M48 T1 (`docs/milestones/M48.md`) — sync the shared WXT build output into
# the Xcode extension target's resource folder.
#
# The `safari-mv2` target is produced by the same WXT pipeline as the
# other targets (`pnpm --filter @context-braid/extension build:safari`,
# `packages/extension/src/core/manifest_targets.ts` pins the manifest
# contract); this script copies it into the committed container so
# `xcodebuild` embeds exactly the bytes CI verified.
#
# Usage (from the repo root):
#   pnpm --filter @context-braid/extension build:safari
#   ./safari-app/Scripts/sync-extension-resources.sh
set -euo pipefail

repo_root="${0:a:h:h:h}"
src="$repo_root/packages/extension/.output/safari-mv2"
dst="$repo_root/safari-app/ContextBraid Extension/www"

if [[ ! -d "$src" ]]; then
  print "error: $src is missing — run \`pnpm --filter @context-braid/extension build:safari\` first" >&2
  exit 1
fi

rm -rf "$dst"
mkdir -p "$dst"
rsync -a "$src/" "$dst/"
print "synced $(find "$dst" -type f | wc -l | tr -d ' ') files into ${dst#$repo_root/}"
