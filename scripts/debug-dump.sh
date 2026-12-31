#!/bin/bash
set -euo pipefail
echo "=== 1. Dossiers détectés dans ~/Documents/Repos ==="
ls -1 "${HOME}/Documents/Repos"
echo ""
echo "=== 2. Derniers logs braidd (~/Library/Logs/ContextBraid/braidd.log) ==="
tail -n 30 "$HOME/Library/Logs/ContextBraid/braidd.log" 2>/dev/null || echo "(aucun log braidd)"
