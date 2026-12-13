#!/usr/bin/env bash
# work-record.sh — the two-verb helper for the git-native issue record ref.
#
#   work-record.sh append <id> <kind> [options]
#   work-record.sh log <id>
#
# The record is a linear, append-only history at refs/issues/<id> (see
# docs/WORKFLOW_GIT_NATIVE.md §2/§3/§5).  Every commit preserves the parent
# tree and adds one fixed-layout file:
#
#   card.md  design.md  verify.md  accept.md
#   reviews/<stage>-<target-sha>-<reviewer-slug>.md
#   ci/<target-sha>.md
#
# A published record commit is never rewritten: append always builds a child
# of the current tip, pushes without --force, and retries a lost race with a
# bounded backoff.
#
# Exit codes: 0 = appended (the new commit oid is printed on stdout);
# 2 = usage; 1 = any refusal or push failure (diagnostics on stderr).
set -eu

# Never hang on a credential prompt; a background agent has no one to answer it.
: "${GIT_TERMINAL_PROMPT:=0}"
export GIT_TERMINAL_PROMPT

PROG="work-record.sh"
MAX_BYTES="${WORK_RECORD_MAX_BYTES:-524288}"
RETRIES="${WORK_RECORD_RETRIES:-5}"

die() { printf '%s: %s\n' "$PROG" "$*" >&2; exit 1; }
warn() { printf '%s: %s\n' "$PROG" "$*" >&2; }
usage() {
    cat >&2 <<EOF
usage: $PROG append <id> <kind> (--body <text>|--file <path>) [options]
       $PROG log <id>
kinds: card design verify accept review ci artifact
options:
  --stage <name>        stage label (default: the kind; review=>verify)
  --target <sha>        required for review and ci
  --decision <d>        review decision: approve|request-changes|comment
  --reviewer <name>     Review-Of reviewer (default: --from)
  --conclusion <c>      ci conclusion: success|failure|timeout|error
  --runner <name>       CI runner (default: --from)
  --log <url|path>      CI log location trailer
  --supersedes <sha>    Supersedes trailer
  --from <principal>    Agent trailer (default: git user.name <user.email>)
  --subject <text>      commit subject (default: derived from the body)
  --author "N <email>"  commit author (default: git config)
  --push <remote>       fetch the remote tip, push without --force, retry races
EOF
    exit 2
}

valid_id() {
    case "$1" in ''|*[!a-z0-9-]*) return 1 ;; esac
    case "$1" in [a-z0-9]*) : ;; *) return 1 ;; esac
    [ ${#1} -le 64 ]
}

valid_token() {
    case "$1" in ''|/*|*/*|*..*) return 1 ;; esac
    case "$1" in [A-Za-z0-9]*) : ;; *) return 1 ;; esac
    case "$1" in *[!A-Za-z0-9._-]*) return 1 ;; esac
    lower=$(printf '%s' "$1" | tr 'A-Z' 'a-z')
    case "$lower" in *.lock) return 1 ;; esac
    [ ${#1} -le 128 ]
}

valid_target() {
    # review/ci targets are commit shas, never branch names
    case "$1" in ''|*[!0-9a-f]*) return 1 ;; esac
    [ ${#1} -ge 7 ] && [ ${#1} -le 64 ]
}

reviewer_slug() {
    # lowercase; keep [a-z0-9._], map anything else to '-', collapse and trim
    # '-', then cap at 32 characters.
    printf '%s' "$1" | tr 'A-Z' 'a-z' \
        | sed -e 's/[^a-z0-9._]/-/g' -e 's/--*/-/g' -e 's/^-//' -e 's/-$//' \
        | cut -c1-32 | sed -e 's/-$//'
}

valid_trailer() {
    # a trailer value must be one line: no CR/LF (header injection)
    case "$1" in *$'\n'*|*$'\r'*) return 1 ;; esac
    [ ${#1} -le 512 ]
}

object_zero() {
    fmt=$(git rev-parse --show-object-format 2>/dev/null || echo sha1)
    case "$fmt" in
        sha256) printf '%064d' 0 ;;
        *)      printf '%040d' 0 ;;
    esac
}

first_line() {
    # first non-empty line, stripped of a Markdown heading marker
    awk 'NF { sub(/^[#]+[[:space:]]*/, ""); print; exit }' "$1"
}

backoff() {
    case "$1" in
        1) sleep 0.2 ;;
        2) sleep 0.5 ;;
        3) sleep 1 ;;
        *) sleep 2 ;;
    esac
}

# ---------------------------------------------------------------- log

cmd_log() {
    [ $# -ge 1 ] || usage
    id="$1"; shift
    id=$(printf '%s' "$id" | tr 'A-Z' 'a-z')
    valid_id "$id" || die "invalid work id (lowercase [a-z0-9-], max 64): $id"
    [ $# -eq 0 ] || die "log takes only <id>"
    ref="refs/issues/$id"
    remote_ref="refs/remotes/origin/issues/$id"
    if git rev-parse -q --verify "$ref" >/dev/null 2>&1; then
        show="$ref"
    elif git rev-parse -q --verify "$remote_ref" >/dev/null 2>&1; then
        show="$remote_ref"
    else
        die "no record ref $ref or $remote_ref; fetch with: git fetch origin '+refs/issues/*:refs/issues/*' (or append with --push origin)"
    fi
    git log --format='%h %s%n%b' "$show"
}

# ---------------------------------------------------------------- append

cmd_append() {
    [ $# -ge 2 ] || usage
    id="$1"; kind="$2"; shift 2
    id=$(printf '%s' "$id" | tr 'A-Z' 'a-z')
    valid_id "$id" || die "invalid work id (lowercase [a-z0-9-], max 64): $id"

    body_set=0; body=""; src_file=""; stage=""; target=""; decision=""
    reviewer=""; conclusion=""; runner=""; logloc=""; supersedes=""; from=""
    subject=""; author=""; push=""; push_set=0

    while [ $# -gt 0 ]; do
        arg="$1"
        case "$arg" in
            --body)     [ $# -ge 2 ] || die "--body requires a value";   body="$2"; body_set=1; shift 2 ;;
            --body=*)   body="${arg#*=}"; body_set=1; shift ;;
            --file)     [ $# -ge 2 ] || die "--file requires a value";   src_file="$2"; shift 2 ;;
            --file=*)   src_file="${arg#*=}"; shift ;;
            --stage)    [ $# -ge 2 ] || die "--stage requires a value";  stage="$2"; shift 2 ;;
            --stage=*)  stage="${arg#*=}"; shift ;;
            --target)   [ $# -ge 2 ] || die "--target requires a value"; target="$2"; shift 2 ;;
            --target=*) target="${arg#*=}"; shift ;;
            --decision) [ $# -ge 2 ] || die "--decision requires a value"; decision="$2"; shift 2 ;;
            --decision=*) decision="${arg#*=}"; shift ;;
            --reviewer) [ $# -ge 2 ] || die "--reviewer requires a value"; reviewer="$2"; shift 2 ;;
            --reviewer=*) reviewer="${arg#*=}"; shift ;;
            --conclusion) [ $# -ge 2 ] || die "--conclusion requires a value"; conclusion="$2"; shift 2 ;;
            --conclusion=*) conclusion="${arg#*=}"; shift ;;
            --runner)   [ $# -ge 2 ] || die "--runner requires a value"; runner="$2"; shift 2 ;;
            --runner=*) runner="${arg#*=}"; shift ;;
            --log)      [ $# -ge 2 ] || die "--log requires a value";    logloc="$2"; shift 2 ;;
            --log=*)    logloc="${arg#*=}"; shift ;;
            --supersedes) [ $# -ge 2 ] || die "--supersedes requires a value"; supersedes="$2"; shift 2 ;;
            --supersedes=*) supersedes="${arg#*=}"; shift ;;
            --from)     [ $# -ge 2 ] || die "--from requires a value";   from="$2"; shift 2 ;;
            --from=*)   from="${arg#*=}"; shift ;;
            --subject)  [ $# -ge 2 ] || die "--subject requires a value"; subject="$2"; shift 2 ;;
            --subject=*) subject="${arg#*=}"; shift ;;
            --author)   [ $# -ge 2 ] || die "--author requires a value"; author="$2"; shift 2 ;;
            --author=*) author="${arg#*=}"; shift ;;
            --push)     [ $# -ge 2 ] || die "--push requires a value";   push="$2"; push_set=1; shift 2 ;;
            --push=*)   push="${arg#*=}"; push_set=1; shift ;;
            --) shift; [ $# -eq 0 ] || die "unexpected positional argument: $1" ;;
            *) die "unknown argument: $arg" ;;
        esac
    done

    case "$push" in -*) die "--push must not start with '-'" ;; esac
    if [ "$push_set" = 1 ] && [ -z "$push" ]; then
        die "--push requires a non-empty remote"
    fi
    if [ "$body_set" = 1 ] && [ -n "$src_file" ]; then
        die "--body and --file are mutually exclusive"
    fi
    if [ "$body_set" = 0 ] && [ -z "$src_file" ]; then
        die "one of --body <text> or --file <path> is required"
    fi

    # identity for the Agent / Reviewer / Runner trailers (resolved before the
    # kind switch because the review path embeds the reviewer slug)
    if [ -z "$from" ]; then
        gname=$(git config user.name 2>/dev/null || true)
        gmail=$(git config user.email 2>/dev/null || true)
        if [ -n "$gname" ] && [ -n "$gmail" ]; then from="$gname <$gmail>"
        elif [ -n "$gname" ]; then from="$gname"
        else from=unknown; fi
    fi
    [ -n "$reviewer" ] || reviewer="$from"
    [ -n "$runner" ] || runner="$from"

    case "$kind" in
        card)     dest=card.md;   [ -n "$stage" ] || stage=card ;;
        design)   dest=design.md; [ -n "$stage" ] || stage=design ;;
        verify)   dest=verify.md; [ -n "$stage" ] || stage=verify ;;
        accept)   dest=accept.md; [ -n "$stage" ] || stage=accept ;;
        review)
            [ -n "$target" ] || die "review append requires --target <sha>"
            [ -n "$stage" ] || stage=verify
            [ -n "$decision" ] || decision=comment
            case "$decision" in approve|request-changes|comment) : ;; *) die "invalid review decision: $decision" ;; esac
            valid_token "$stage" || die "invalid stage: $stage"
            valid_target "$target" || die "invalid target (a 7-64 hex sha is required): $target"
            rslug=$(reviewer_slug "$reviewer")
            [ -n "$rslug" ] || die "cannot derive a reviewer slug from: $reviewer"
            dest="reviews/${stage}-${target}-${rslug}.md"
            ;;
        ci)
            [ -n "$target" ] || die "ci append requires --target <sha>"
            [ -n "$conclusion" ] || die "ci append requires --conclusion"
            case "$conclusion" in success|failure|timeout|error) : ;; *) die "invalid ci conclusion: $conclusion" ;; esac
            [ -n "$stage" ] || stage=verify
            valid_target "$target" || die "invalid target (a 7-64 hex sha is required): $target"
            dest="ci/${target}.md"
            ;;
        artifact)
            [ -n "$stage" ] || die "artifact append requires --stage <name>"
            valid_token "$stage" || die "invalid stage: $stage"
            dest="${stage}.md"
            ;;
        *) die "unsupported kind: $kind (card|design|verify|accept|review|ci|artifact)" ;;
    esac
    [ -z "$stage" ] || valid_token "$stage" || die "invalid stage: $stage"

    tmp=$(mktemp -d "${TMPDIR:-/tmp}/work-record.XXXXXX") || die "cannot create temp dir"
    trap 'rm -rf "$tmp"' EXIT HUP INT TERM

    if [ "$body_set" = 1 ]; then
        printf '%s\n' "$body" > "$tmp/content"
    else
        [ -f "$src_file" ] || die "no such file: $src_file"
        fbytes=$(wc -c < "$src_file" | tr -d ' ') || die "cannot stat $src_file"
        [ "$fbytes" -le "$MAX_BYTES" ] || die "document is $fbytes bytes; limit is $MAX_BYTES"
        cat -- "$src_file" > "$tmp/content" || die "cannot read $src_file"
    fi

    bytes=$(wc -c < "$tmp/content" | tr -d ' ')
    [ "$bytes" -le "$MAX_BYTES" ] || die "document is $bytes bytes; limit is $MAX_BYTES"
    nonnul=$(LC_ALL=C tr -d '\000' < "$tmp/content" | wc -c | tr -d ' ')
    [ "$bytes" = "$nonnul" ] || die "refusing a binary document (NUL byte)"

    git rev-parse --git-dir >/dev/null 2>&1 || die "not inside a git repository"
    ZERO=$(object_zero)

    for pair in "from:$from" "reviewer:$reviewer" "runner:$runner" \
                "log:$logloc" "supersedes:$supersedes" "target:$target" \
                "stage:$stage"; do
        pname=${pair%%:*}; pvalue=${pair#*:}
        if [ -n "$pvalue" ]; then
            valid_trailer "$pvalue" || die "--$pname must be one line (trailer injection)"
        fi
    done

    if [ -z "$subject" ]; then
        case "$kind" in
            review) subject="$decision $stage $target" ;;
            ci)     subject="$conclusion $target" ;;
            *)      subject=$(first_line "$tmp/content") ;;
        esac
    fi
    [ -n "$subject" ] || subject="$kind $stage"
    subject=$(printf '%s' "$subject" | tr '\n\r' '  ' | cut -c1-72)

    {
        printf '%s(%s): %s\n\n' "$kind" "$id" "$subject"
        printf 'Stage: %s\n' "$stage"
        printf 'Agent: %s\n' "$from"
        case "$kind" in
            review)
                printf 'Review-Of: %s\n' "$target"
                printf 'Decision: %s\n' "$decision"
                printf 'Reviewer: %s\n' "$reviewer"
                printf 'Findings: %s\n' "$dest"
                ;;
            ci)
                printf 'Commit: %s\n' "$target"
                printf 'Conclusion: %s\n' "$conclusion"
                printf 'Runner: %s\n' "$runner"
                if [ -n "$logloc" ]; then printf 'Log: %s\n' "$logloc"; fi
                ;;
        esac
        if [ -n "$supersedes" ]; then printf 'Supersedes: %s\n' "$supersedes"; fi
        :
    } > "$tmp/msg"

    if [ -n "$author" ]; then
        case "$author" in
            *'<'*'>'*) : ;;
            *) die "--author must be \"Name <email>\"" ;;
        esac
        an=${author%%<*}
        an=$(printf '%s' "$an" | sed 's/[[:space:]]*$//')
        ae=${author#*<}; ae=${ae%%>*}
        [ -n "$an" ] && [ -n "$ae" ] || die "--author must be \"Name <email>\""
        valid_trailer "$an" || die "--author name must be one line"
        valid_trailer "$ae" || die "--author email must be one line"
        export GIT_AUTHOR_NAME="$an" GIT_AUTHOR_EMAIL="$ae"
    fi
    git config user.name >/dev/null 2>&1 || die "git user.name is not configured"
    git config user.email >/dev/null 2>&1 || die "git user.email is not configured"

    # build one child of <parent>; sets REPLY_OID and returns 2 on a path clash
    build_commit() {
        parent="$1"
        index="$tmp/index"
        rm -f "$index"
        if [ -n "$parent" ]; then
            GIT_INDEX_FILE="$index" git read-tree "$parent^{tree}" || return 1
            if [ "$kind" = review ] || [ "$kind" = ci ]; then
                if GIT_INDEX_FILE="$index" git ls-files --error-unmatch -- "$dest" >/dev/null 2>&1; then
                    warn "refusing to overwrite an existing record path: $dest"
                    return 2
                fi
            fi
        else
            GIT_INDEX_FILE="$index" git read-tree --empty || return 1
        fi
        blob=$(git hash-object -w --stdin < "$tmp/content") || return 1
        GIT_INDEX_FILE="$index" git update-index --add --cacheinfo "100644,$blob,$dest" || return 1
        tree=$(GIT_INDEX_FILE="$index" git write-tree) || return 1
        if [ -n "$parent" ]; then
            REPLY_OID=$(git commit-tree "$tree" -p "$parent" -F "$tmp/msg") || return 1
        else
            REPLY_OID=$(git commit-tree "$tree" -F "$tmp/msg") || return 1
        fi
        return 0
    }

    # resolve the parent the new commit must build on
    resolve_parent() {
        PARENT=""
        # the local ref is authoritative when it exists; otherwise read the
        # remote-tracking ref that the documented fetch refspec maintains.
        LOCAL_REF=$(git rev-parse -q --verify "refs/issues/$id" 2>/dev/null || true)
        lt="$LOCAL_REF"
        [ -n "$lt" ] || lt=$(git rev-parse -q --verify "refs/remotes/origin/issues/$id" 2>/dev/null || true)
        if [ -n "$push" ]; then
            if ! out=$(git ls-remote "$push" "refs/issues/$id" 2>"$tmp/lsremote.err"); then
                cat "$tmp/lsremote.err" >&2
                die "cannot read remote $push"
            fi
            rt=$(printf '%s\n' "$out" | awk 'NR == 1 { print $1 }')
            if [ -n "$rt" ]; then
                git fetch -q --no-tags "$push" "+refs/issues/$id:refs/work-record/remote/$id" \
                    || die "cannot fetch refs/issues/$id from $push"
                rt=$(git rev-parse -q --verify "refs/work-record/remote/$id" 2>/dev/null || true)
            fi
            if [ -n "$lt" ] && [ -n "$rt" ] && [ "$lt" != "$rt" ]; then
                if git merge-base --is-ancestor "$lt" "$rt"; then
                    PARENT="$rt"
                elif git merge-base --is-ancestor "$rt" "$lt"; then
                    # the local ref is ahead of the remote; build on it so the
                    # push fast-forwards instead of being refused as diverged.
                    PARENT="$lt"
                else
                    die "local refs/issues/$id and the remote tip have diverged; refusing to drop unpublished commits"
                fi
            elif [ -n "$rt" ]; then
                PARENT="$rt"
            else
                PARENT="$lt"
            fi
        else
            PARENT="$lt"
        fi
    }

    attempt=0
    while :; do
        resolve_parent
        rc=0
        build_commit "$PARENT" || rc=$?
        if [ "$rc" = 2 ]; then die "a review/ci finding for this target already exists"; fi
        [ "$rc" = 0 ] || die "failed to build the record commit"

        if [ -n "$push" ]; then
            if git push "$push" "$REPLY_OID:refs/issues/$id" >"$tmp/push.out" 2>"$tmp/push.err"; then
                # CAS on the local tip we resolved; never blind-write it.
                git update-ref "refs/issues/$id" "$REPLY_OID" "${LOCAL_REF:-$ZERO}" 2>/dev/null \
                    || warn "pushed, but could not fast-forward the local record ref (it moved concurrently)"
                printf '%s\n' "$REPLY_OID"
                exit 0
            fi
            if grep -qE 'non-fast-forward|fetch first|stale info|cannot lock ref' "$tmp/push.err"; then
                attempt=$((attempt + 1))
                if [ "$attempt" -gt "$RETRIES" ]; then
                    cat "$tmp/push.err" >&2
                    die "push failed after $RETRIES retries (no force-push was attempted)"
                fi
                warn "record push lost a race; retry $attempt/$RETRIES"
                backoff "$attempt"
                continue
            fi
            cat "$tmp/push.err" >&2
            die "push failed"
        fi

        old="${LOCAL_REF:-$ZERO}"
        if uerr=$(git update-ref "refs/issues/$id" "$REPLY_OID" "$old" 2>&1); then
            printf '%s\n' "$REPLY_OID"
            exit 0
        fi
        case "$uerr" in
            *"but expected"*|*"cannot lock ref"*) : ;;
            *) die "update-ref failed: $uerr" ;;
        esac
        attempt=$((attempt + 1))
        if [ "$attempt" -gt "$RETRIES" ]; then
            die "record update lost $RETRIES local races"
        fi
        warn "local record update lost a race; retry $attempt/$RETRIES"
        backoff "$attempt"
    done
}

cmd="${1:-}"
if [ $# -gt 0 ]; then shift; fi
case "$cmd" in
    append) cmd_append "$@" ;;
    log)    cmd_log "$@" ;;
    -h|--help|help) usage ;;
    *) usage ;;
esac
