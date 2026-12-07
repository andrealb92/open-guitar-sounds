#!/bin/sh
# Exercise .githooks/commit-msg against representative commit messages.
set -eu

root=$(git rev-parse --show-toplevel)
hook="$root/.githooks/commit-msg"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT HUP INT TERM

check() {
    name=$1
    expected=$2
    if ! cmp -s "$tmp/msg" "$expected"; then
        echo "FAIL: $name" >&2
        diff -u "$expected" "$tmp/msg" >&2 || true
        exit 1
    fi
    echo "ok: $name"
}

# A trailing Claude block is removed, including the session line and the
# blank lines it left behind.
printf 'feat: thing\n\nBody.\n\nCo-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>\nClaude-Session: https://example.invalid/session\n' > "$tmp/msg"
printf 'feat: thing\n\nBody.\n' > "$tmp/expected"
"$hook" "$tmp/msg"
check "trailing block" "$tmp/expected"

# A Claude trailer that is not last must not leave a hole in the trailer block.
printf 'feat: thing\n\nBody.\n\nCo-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>\nCo-Authored-By: Jane Doe <jane@example.com>\n' > "$tmp/msg"
printf 'feat: thing\n\nBody.\n\nCo-Authored-By: Jane Doe <jane@example.com>\n' > "$tmp/expected"
"$hook" "$tmp/msg"
check "trailer followed by a human co-author" "$tmp/expected"

# A trailer with no name or address after "Claude" is removed too.
printf 'feat: thing\n\nCo-Authored-By: Claude\n' > "$tmp/msg"
printf 'feat: thing\n' > "$tmp/expected"
"$hook" "$tmp/msg"
check "bare trailer" "$tmp/expected"

# CRLF messages keep their line endings and still drop the trailer.
printf 'feat: thing\r\n\r\nCo-Authored-By: Claude <noreply@anthropic.com>\r\n' > "$tmp/msg"
printf 'feat: thing\r\n' > "$tmp/expected"
"$hook" "$tmp/msg"
check "crlf" "$tmp/expected"

# A message without AI trailers is left byte-for-byte unchanged.
printf 'feat: thing\n\nCo-Authored-By: Jane Doe <jane@example.com>\n\nRefs #1\n' > "$tmp/msg"
cp "$tmp/msg" "$tmp/expected"
"$hook" "$tmp/msg"
check "untouched message" "$tmp/expected"

echo "commit-msg hook: all cases passed."
