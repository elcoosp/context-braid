#!/bin/bash
set -euo pipefail
echo "=== 1. Socket get_dashboard ==="
BRAID_SOCK="${BRAID_SOCK:-$HOME/Library/Application Support/ContextBraid/run/braid.sock}" python3 - << 'PY'
import os
import socket

s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.settimeout(2)
s.connect(os.environ["BRAID_SOCK"])
s.sendall(b'{"type":"get_dashboard"}\n')
print(s.recv(65536).decode("utf-8", errors="replace"))
PY
echo "=== 2. Logs braid daemon (~/Library/Logs/ContextBraid/braidd.log) ==="
tail -n 30 "$HOME/Library/Logs/ContextBraid/braidd.log" 2>/dev/null || echo "(aucun log)"
