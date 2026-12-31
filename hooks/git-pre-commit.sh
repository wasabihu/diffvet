#!/usr/bin/env bash
set -euo pipefail
# Drop into .git/hooks/pre-commit && chmod +x .git/hooks/pre-commit
# Or install automatically with: diffvet hook install --agent git-pre-commit
if command -v diffvet >/dev/null 2>&1; then
  diffvet hook run --protocol generic --staged
fi
