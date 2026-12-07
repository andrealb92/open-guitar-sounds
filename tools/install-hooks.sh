#!/bin/sh
# Point git at the versioned hooks in .githooks/ for this clone.
set -eu

cd "$(git rev-parse --show-toplevel)"
git config core.hooksPath .githooks
echo "Git hooks enabled (core.hooksPath=.githooks)."
echo "pre-push runs fmt, clippy and test; commit-msg drops AI co-author and session trailers."
echo "Bypass a single command with: git push --no-verify or git commit --no-verify"
