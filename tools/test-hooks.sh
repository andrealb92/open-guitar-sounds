#!/bin/sh
# Exercise .githooks/commit-msg and .githooks/pre-push against representative inputs.
set -eu

root=$(git rev-parse --show-toplevel)
commit_hook="$root/.githooks/commit-msg"
push_hook="$root/.githooks/pre-push"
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
"$commit_hook" "$tmp/msg"
check "trailing block" "$tmp/expected"

# A Claude trailer that is not last must not leave a hole in the trailer block.
printf 'feat: thing\n\nBody.\n\nCo-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>\nCo-Authored-By: Jane Doe <jane@example.com>\n' > "$tmp/msg"
printf 'feat: thing\n\nBody.\n\nCo-Authored-By: Jane Doe <jane@example.com>\n' > "$tmp/expected"
"$commit_hook" "$tmp/msg"
check "trailer followed by a human co-author" "$tmp/expected"

# A trailer with no name or address after "Claude" is removed too.
printf 'feat: thing\n\nCo-Authored-By: Claude\n' > "$tmp/msg"
printf 'feat: thing\n' > "$tmp/expected"
"$commit_hook" "$tmp/msg"
check "bare trailer" "$tmp/expected"

# CRLF messages keep their line endings and still drop the trailer.
printf 'feat: thing\r\n\r\nCo-Authored-By: Claude <noreply@anthropic.com>\r\n' > "$tmp/msg"
printf 'feat: thing\r\n' > "$tmp/expected"
"$commit_hook" "$tmp/msg"
check "crlf" "$tmp/expected"

# A message without AI trailers is left byte-for-byte unchanged.
printf 'feat: thing\n\nCo-Authored-By: Jane Doe <jane@example.com>\n\nRefs #1\n' > "$tmp/msg"
cp "$tmp/msg" "$tmp/expected"
"$commit_hook" "$tmp/msg"
check "untouched message" "$tmp/expected"

echo "commit-msg hook: all cases passed."

# The pre-push hook only has to decide whether to run the checks, so stub cargo
# out and count the calls instead of running the real checks.
stub="$tmp/stub"
mkdir -p "$stub"
cat > "$stub/cargo" <<'EOF'
#!/bin/sh
printf '%s\n' "$*" >> "$PREPUSH_TEST_LOG"
if [ "${PREPUSH_TEST_FAIL:-}" = "$1" ]; then
    exit 1
fi
exit 0
EOF
chmod +x "$stub/cargo"

log="$tmp/cargo.log"
expected_log="$tmp/cargo.expected"
zero=0000000000000000000000000000000000000000
sha=1111111111111111111111111111111111111111
other=2222222222222222222222222222222222222222
all_checks='fmt --all -- --check
clippy --workspace --all-targets -- -D warnings
test --workspace'

# Run the hook with one argument per stdin ref line. No arguments means empty
# stdin, as git provides when the hook is run by hand.
run_hook() {
    if [ "$#" -eq 0 ]; then
        PATH="$stub:$PATH" PREPUSH_TEST_LOG="$log" PREPUSH_TEST_FAIL="${fail_stage:-}" \
            "$push_hook" < /dev/null
    else
        printf '%s\n' "$@" | PATH="$stub:$PATH" PREPUSH_TEST_LOG="$log" \
            PREPUSH_TEST_FAIL="${fail_stage:-}" "$push_hook"
    fi
}

run_push() {
    name=$1
    expected=$2
    shift 2
    fail_stage=
    : > "$log"
    if output=$(run_hook "$@" 2>&1); then
        status=0
    else
        status=$?
    fi
    if [ "$status" -ne 0 ]; then
        echo "FAIL: $name: hook exited with status $status" >&2
        printf '%s\n' "$output" >&2
        exit 1
    fi
    if [ -n "$expected" ]; then
        printf '%s\n' "$expected" > "$expected_log"
    else
        : > "$expected_log"
    fi
    if ! cmp -s "$expected_log" "$log"; then
        echo "FAIL: $name: unexpected cargo calls" >&2
        diff -u "$expected_log" "$log" >&2 || true
        printf '%s\n' "$output" >&2
        exit 1
    fi
    echo "ok: $name"
}

run_push "branch push runs the checks" "$all_checks" \
    "refs/heads/feature $sha refs/heads/feature $other"

# A new branch has no remote sha yet, but the commit still needs checking.
run_push "branch creation runs the checks" "$all_checks" \
    "refs/heads/new $sha refs/heads/new $zero"

# The local sha is all zeros, so the remote branch is being deleted.
run_push "branch deletion skips the checks" "" \
    "(delete) $zero refs/heads/gone $other"

# The remote ref is a tag, so there is no branch commit to check.
run_push "tag push skips the checks" "" \
    "refs/tags/v1.0.0 $sha refs/tags/v1.0.0 $zero"

# Skips and real pushes in the same command still run the checks only once.
run_push "tag and branch push runs the checks once" "$all_checks" \
    "refs/tags/v1.0.0 $sha refs/tags/v1.0.0 $zero" \
    "refs/heads/feature $sha refs/heads/feature $other"

run_push "deletion and branch push runs the checks once" "$all_checks" \
    "(delete) $zero refs/heads/gone $other" \
    "refs/heads/feature $sha refs/heads/feature $other"

run_push "empty stdin runs the checks" "$all_checks"

# A blank line is not a ref line, so it must not be mistaken for a deletion.
run_push "blank stdin line runs the checks" "$all_checks" ""

# A failing check stops the hook and keeps the bypass hint.
fail_stage=clippy
: > "$log"
if output=$(run_hook "refs/heads/feature $sha refs/heads/feature $other" 2>&1); then
    echo "FAIL: failing check: hook exited 0" >&2
    exit 1
fi
case $output in
    *"git push --no-verify"*) ;;
    *)
        echo "FAIL: failing check: output does not mention 'git push --no-verify'" >&2
        printf '%s\n' "$output" >&2
        exit 1
        ;;
esac
echo "ok: failing check stops the hook with the bypass hint"
fail_stage=

echo "pre-push hook: all cases passed."
