#!/usr/bin/env bash
set -euo pipefail
# Drop into .git/hooks/pre-commit && chmod +x .git/hooks/pre-commit
if command -v diffvet >/dev/null 2>&1; then
  diffvet check --staged
fi
