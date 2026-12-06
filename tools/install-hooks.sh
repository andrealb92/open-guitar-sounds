#!/bin/sh
# Point git at the versioned hooks in .githooks/ for this clone.
set -eu

cd "$(git rev-parse --show-toplevel)"
git config core.hooksPath .githooks
echo "Git hooks enabled (core.hooksPath=.githooks)."
echo "Bypass a single push with: git push --no-verify"
