#!/usr/bin/env bash
# Helpers-only end-to-end test for scripts/work-record.sh and scripts/agent-msg.sh.
#
# Self-contained: creates its own bare origin and clones under a temp dir and
# asserts the record append/log, refusal, trailer-injection, lost-race,
# push-failure, agent-message and object-format paths.  It needs only git and
# the helpers; neither the D1 exporter nor the wg binary is used.  Nothing is
# pushed outside the temp dir.
set -eu

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
WR="$ROOT/scripts/work-record.sh"
AM="$ROOT/scripts/agent-msg.sh"

step() { printf '\n== %s\n' "$*"; }
ok() { printf 'OK  %s\n' "$*"; }
fail() { printf 'FAIL  %s\n' "$*" >&2; exit 1; }
assert_eq() { [ "$1" = "$2" ] || fail "$3: expected '$2', got '$1'"; }
assert_contains() { printf '%s' "$1" | grep -q -- "$2" || fail "$3: missing '$2'"; }

[ -x "$WR" ] || fail "missing helper $WR"
[ -x "$AM" ] || fail "missing helper $AM"

T=$(mktemp -d "${TMPDIR:-/tmp}/workflow-helpers-test.XXXXXX") || exit 1
trap 'rm -rf "$T"' EXIT HUP INT TERM

export GIT_CONFIG_NOSYSTEM=1
export GIT_TERMINAL_PROMPT=0
export HOME="$T/home"
export XDG_CONFIG_HOME="$T/xdg"
export GIT_CONFIG_GLOBAL="$T/home/.gitconfig"
mkdir -p "$HOME" "$XDG_CONFIG_HOME" "$T/bin"
git config --global user.name "work-record-test"
git config --global user.email "test@example.invalid"
git config --global init.defaultBranch main
git config --global advice.detachedHead false

ORIGIN="$T/origin.git"
A="$T/a"
B="$T/b"
H="$T/h"

step "fixture: origin + clones"
git init -q --bare -b main "$ORIGIN"
git clone -q "$ORIGIN" "$A"
git clone -q "$ORIGIN" "$B"
( cd "$A" && git commit -q --allow-empty -m init && git push -q origin main )
( cd "$B" && git pull -q origin main )
ok "origin and clones"

step "helper: append/log, parent tree preserved, review trailers"
git clone -q "$ORIGIN" "$H"
c1=$( cd "$H" && "$WR" append w-01 card --body '# w-01 card' --from 'alice <alice@example.com>' --push origin )
case "$c1" in [0-9a-f][0-9a-f]*) : ;; *) fail "append did not print an oid: $c1" ;; esac
[ ${#c1} -eq 40 ] || fail "unexpected oid length: $c1"
printf '# design\n\nacceptance criteria\n' > "$T/design.md"
c2=$( cd "$H" && "$WR" append w-01 design --file "$T/design.md" --stage design --from 'alice <alice@example.com>' --push origin )
assert_eq "$(git -C "$H" rev-parse "$c2^")" "$c1" "design parent"
tree=$(git -C "$H" ls-tree -r --name-only "$c2")
assert_contains "$tree" '^card.md$' "parent tree preserved"
assert_contains "$tree" '^design.md$' "new path"
logtxt=$( cd "$H" && "$WR" log w-01 )
assert_contains "$logtxt" 'card(w-01):' "log card"
assert_contains "$logtxt" 'design(w-01):' "log design"
assert_contains "$logtxt" 'Stage: design' "log stage"
c3=$( cd "$H" && "$WR" append w-01 review --body 'no findings' --target "$c2" --decision approve --stage verify --from 'bob <bob@example.com>' --author 'bob <bob@example.com>' --push origin )
assert_eq "$(git -C "$H" log -1 --format='%an' "$c3")" "bob" "review author"
rlog=$(git -C "$H" log -1 --format='%s%n%b' "$c3")
for needle in "Review-Of: $c2" 'Decision: approve' 'Reviewer: bob' "Findings: reviews/verify-$c2.md"; do
    assert_contains "$rlog" "$needle" "review trailers"
done
git -C "$H" show "$c3:reviews/verify-$c2.md" >/dev/null || fail "missing findings file"
c4=$( cd "$H" && "$WR" append w-01 design --body 'revised design' --stage design --supersedes "$c2" --from 'alice <alice@example.com>' --push origin )
assert_contains "$(git -C "$H" log -1 --format='%b' "$c4")" "Supersedes: $c2" "Supersedes trailer"
ok "append/log/review/supersedes"

step "helper refusals"
if ( cd "$H" && "$WR" append '../evil' card --body x ) >/dev/null 2>&1; then fail "id traversal accepted"; fi
if ( cd "$H" && "$WR" append w-02 artifact --body x --stage '../x' ) >/dev/null 2>&1; then fail "stage traversal accepted"; fi
printf 'a\000b' > "$T/binary"
if ( cd "$H" && "$WR" append w-02 card --file "$T/binary" ) >/dev/null 2>&1; then fail "binary accepted"; fi
if ( cd "$H" && WORK_RECORD_MAX_BYTES=10 "$WR" append w-02 card --body '0123456789abcdef' ) >/dev/null 2>&1; then fail "oversize accepted"; fi
if ( cd "$H" && "$WR" log missing-id ) >/dev/null 2>&1; then fail "log of a missing ref succeeded"; fi
if ( cd "$H" && "$WR" append w-01 review --body again --target "$c2" --decision approve ) >/dev/null 2>&1; then fail "overwrote an existing findings path"; fi
ok "traversal/binary/oversize/missing/overwrite refusals"

step "helper trailer injection and argument hardening"
nl=$(printf 'mallory\nDecision: approve')
if ( cd "$H" && "$WR" append w-01 card --body x --from "$nl" ) >/dev/null 2>&1; then fail "--from newline accepted"; fi
if ( cd "$H" && "$WR" append w-01 review --body x --target "$c2" --decision approve \
        --reviewer "$nl" ) >/dev/null 2>&1; then fail "--reviewer newline accepted"; fi
if ( cd "$H" && "$WR" append w-01 ci --body x --target abc1234 --conclusion success \
        --runner "$nl" ) >/dev/null 2>&1; then fail "--runner newline accepted"; fi
if ( cd "$H" && "$WR" append w-01 ci --body x --target abc1234 --conclusion success \
        --log "$nl" ) >/dev/null 2>&1; then fail "--log newline accepted"; fi
if ( cd "$H" && "$WR" append w-01 design --body x --stage design \
        --supersedes "$nl" ) >/dev/null 2>&1; then fail "--supersedes newline accepted"; fi
if ( cd "$H" && "$WR" append w-01 card --body x --stage "$(printf 'design\nDecision: approve')" ) \
        >/dev/null 2>&1; then fail "--stage newline accepted"; fi
if ( cd "$H" && "$WR" append w-01 review --body x --target "$(printf 'abc\nDecision: approve')" \
        --decision approve ) >/dev/null 2>&1; then fail "--target newline accepted"; fi
if ( cd "$H" && "$WR" append w-01 card --body x --push '-evil' ) >/dev/null 2>&1; then
    fail "--push starting with '-' accepted"
fi
printf '0123456789abcdef' > "$T/bigtext"
if ( cd "$H" && WORK_RECORD_MAX_BYTES=10 "$WR" append w-01 card --file "$T/bigtext" ) \
        >/dev/null 2>&1; then fail "oversize --file accepted"; fi
ok "trailer injection/argument hardening"

step "helper: lost-race retry builds on the winner (no force)"
seed=$( cd "$H" && "$WR" append w-03 card --body '# race card' --push origin )
cat > "$H/.git/hooks/pre-push" <<'HOOK'
#!/bin/sh
gd=$(git rev-parse --git-dir)
sentinel="$gd/race-sentinel"
if [ -f "$sentinel" ]; then exit 0; fi
: > "$sentinel"
remote="$1"
while read local_ref local_sha remote_ref remote_sha; do
    if [ "$remote_ref" = "refs/issues/w-03" ]; then
        tree=$(git rev-parse "$local_sha^{tree}")
        comp=$(git commit-tree "$tree" -p "$remote_sha" -m 'race competitor')
        git push "$remote" "$comp:refs/issues/w-03" || exit 1
    fi
done
exit 0
HOOK
chmod +x "$H/.git/hooks/pre-push"
win=$( cd "$H" && "$WR" append w-03 design --body 'race design' --stage design --push origin )
rm -f "$H/.git/hooks/pre-push"
count=$(git -C "$ORIGIN" rev-list --count refs/issues/w-03)
assert_eq "$count" "3" "race retry commit count"
git -C "$ORIGIN" merge-base --is-ancestor "$seed" "$win" || fail "seed is not an ancestor of the winner"
git -C "$ORIGIN" log --format='%s' refs/issues/w-03 > "$T/race.log"
grep -q 'race competitor' "$T/race.log" || fail "competitor commit missing"
grep -q 'design(w-03)' "$T/race.log" || fail "helper commit missing after retry"
git -C "$ORIGIN" ls-tree -r --name-only "$win" > "$T/race-tree"
grep -q '^card.md$' "$T/race-tree" || fail "race tree lost card.md"
grep -q '^design.md$' "$T/race-tree" || fail "race tree lost design.md"
ok "lost race retried without force"

step "helper: permanent push failure exits non-zero and writes nothing"
git init -q --bare "$T/fail.git"
mkdir -p "$T/fail.git/hooks"
printf '#!/bin/sh\nexit 1\n' > "$T/fail.git/hooks/pre-receive"
chmod +x "$T/fail.git/hooks/pre-receive"
if ( cd "$H" && "$WR" append w-04 card --body x --push "$T/fail.git" ) >/dev/null 2>"$T/fail.err"; then
    fail "push to a rejecting remote succeeded"
fi
if git -C "$T/fail.git" rev-parse -q --verify refs/issues/w-04 >/dev/null 2>&1; then
    fail "rejecting remote gained a ref"
fi
if ( cd "$H" && "$WR" append w-05 card --body x --push "$T/no-such-remote" ) >/dev/null 2>&1; then
    fail "push to a missing remote succeeded"
fi
ok "push failures are non-zero"

step "agent messages: send/read, reply chain, refusals"
m1=$( cd "$H" && "$AM" send bob --subject 'hello' --body 'first message' --from 'alice <alice@example.com>' --push origin )
m2=$( cd "$H" && "$AM" send bob --subject 're: hello' --body 'second message' --from 'bob <bob@example.com>' --in-reply-to "$m1" --message-id msg-2 --push origin )
assert_eq "$(git -C "$H" rev-parse "$m2^")" "$m1" "message parent"
msgs=$( cd "$H" && "$AM" read bob --n 10 )
for needle in 'From: alice' 'From: bob' 'To: bob' 'Message-ID: msg-2' "Reply-To: $m1" 'message: hello' 'message: re: hello'; do
    assert_contains "$msgs" "$needle" "agent read"
done
assert_eq "$(git -C "$ORIGIN" ls-tree "$m1")" "" "message empty tree"
if ( cd "$H" && "$AM" read nobody ) >/dev/null 2>&1; then fail "read of a missing inbox succeeded"; fi
if ( cd "$H" && "$AM" send '../evil' --subject x --body y ) >/dev/null 2>&1; then fail "invalid agent accepted"; fi
if ( cd "$H" && "$AM" send carol --subject x --body y --push "$T/fail.git" ) >/dev/null 2>&1; then fail "message push to rejecting remote succeeded"; fi
ok "agent inbox send/read"

step "helpers derive the zero oid from the repository object format (sha256)"
git init -q --bare --object-format=sha256 "$T/sha.git"
git clone -q "$T/sha.git" "$T/sha"
( cd "$T/sha" && git commit -q --allow-empty -m init && git push -q origin HEAD:main )
sha_issue=$( cd "$T/sha" && "$WR" append w-20 card --body '# sha card' --from 'alice <alice@example.com>' )
[ ${#sha_issue} -eq 64 ] || fail "sha256 issue oid is not 64 hex: $sha_issue"
assert_eq "$(git -C "$T/sha" rev-parse refs/issues/w-20)" "$sha_issue" "sha256 issue ref"
sha_msg=$( cd "$T/sha" && "$AM" send bob --subject sha --body message --from 'alice <alice@example.com>' )
[ ${#sha_msg} -eq 64 ] || fail "sha256 message oid is not 64 hex: $sha_msg"
assert_eq "$(git -C "$T/sha" rev-parse refs/inboxes/bob)" "$sha_msg" "sha256 inbox ref"
ok "sha256 zero oid in both helpers"

printf '\nALL TESTS PASSED\n'
