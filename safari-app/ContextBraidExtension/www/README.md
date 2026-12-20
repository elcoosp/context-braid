# www — the extension resources the Xcode target embeds

This folder is **build output, not source**: it holds the shared WXT
`safari-mv2` build (`pnpm --filter @context-braid/extension build:safari`)
synced in by `../Scripts/sync-extension-resources.sh`, and the Xcode
copy-files phase embeds it into the extension bundle as `www/`.

The placeholder file keeps the folder in git between syncs; the CI
`safari-container` job always syncs a fresh build before `xcodebuild`,
so what ships is byte-identical to what the js job verified.
