#!/usr/bin/env bash
# agent-msg.sh — the two-verb helper for agent-to-agent messages.
#
#   agent-msg.sh send <agent> --subject <s> (--body <text>|--file <path>) [options]
#   agent-msg.sh read <agent> [--n N]
#
# Each agent owns one linear, append-only inbox at refs/inboxes/<agent>
# (docs/WORKFLOW_GIT_NATIVE.md §3.5).  A message is an empty-tree commit whose
# body is the message and whose trailers are the envelope (From, To,
# Message-ID, optional Reply-To).  A published message is never rewritten:
# send pushes without --force and retries a lost race with bounded backoff.
#
# Exit codes: 0 = sent (the new commit oid is printed on stdout) or read;
# 2 = usage; 1 = any refusal or push failure (diagnostics on stderr).
set -eu

# Never hang on a credential prompt; a background agent has no one to answer it.
: "${GIT_TERMINAL_PROMPT:=0}"
export GIT_TERMINAL_PROMPT

PROG="agent-msg.sh"
MAX_BYTES="${AGENT_MSG_MAX_BYTES:-524288}"
RETRIES="${AGENT_MSG_RETRIES:-5}"

die() { printf '%s: %s\n' "$PROG" "$*" >&2; exit 1; }
warn() { printf '%s: %s\n' "$PROG" "$*" >&2; }
usage() {
    cat >&2 <<EOF
usage: $PROG send <agent> --subject <s> (--body <text>|--file <path>) [options]
       $PROG read <agent> [--n N]
options for send:
  --from <name>          From trailer (default: git user.name <user.email>)
  --in-reply-to <id>     Reply-To trailer
  --message-id <id>      Message-ID (default: generated; unique per send)
  --push <remote>        fetch the inbox tip, push without --force, retry races
options for read:
  --n N                  show at most N newest messages (default 20; 0 = all)
EOF
    exit 2
}

valid_agent() {
    case "$1" in ''|/*|*/*|*..*) return 1 ;; esac
    case "$1" in [A-Za-z0-9]*) : ;; *) return 1 ;; esac
    case "$1" in *[!A-Za-z0-9._@-]*) return 1 ;; esac
    lower=$(printf '%s' "$1" | tr 'A-Z' 'a-z')
    case "$lower" in *.lock) return 1 ;; esac
    [ ${#1} -le 255 ] || return 1
    git check-ref-format "refs/inboxes/$1" >/dev/null 2>&1
}

valid_envelope() {
    # one line: no LF and no CR (header injection)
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

backoff() {
    case "$1" in
        1) sleep 0.2 ;;
        2) sleep 0.5 ;;
        3) sleep 1 ;;
        *) sleep 2 ;;
    esac
}

# ---------------------------------------------------------------- read

cmd_read() {
    [ $# -ge 1 ] || usage
    agent="$1"; shift
    valid_agent "$agent" || die "invalid agent name: $agent"
    limit=20
    while [ $# -gt 0 ]; do
        arg="$1"
        case "$arg" in
            --n)   [ $# -ge 2 ] || die "--n requires a value"; limit="$2"; shift 2 ;;
            --n=*) limit="${arg#*=}"; shift ;;
            *) die "unknown argument: $arg" ;;
        esac
    done
    case "$limit" in ''|*[!0-9]*) die "--n must be a non-negative integer" ;; esac
    ref="refs/inboxes/$agent"
    remote_ref="refs/remotes/origin/inboxes/$agent"
    if git rev-parse -q --verify "$ref" >/dev/null 2>&1; then
        show="$ref"
    elif git rev-parse -q --verify "$remote_ref" >/dev/null 2>&1; then
        show="$remote_ref"
    else
        die "no inbox ref $ref or $remote_ref; fetch with: git fetch origin '+refs/inboxes/*:refs/inboxes/*' (or send with --push origin)"
    fi
    if [ "$limit" = 0 ]; then
        git log --format='%h %s%n%b' "$show"
    else
        git log -n "$limit" --format='%h %s%n%b' "$show"
    fi
}

# ---------------------------------------------------------------- send

cmd_send() {
    [ $# -ge 1 ] || usage
    agent="$1"; shift
    valid_agent "$agent" || die "invalid agent name: $agent"

    subject=""; subject_set=0; body_set=0; body=""; src_file=""
    from=""; reply_to=""; message_id=""; push=""; push_set=0

    while [ $# -gt 0 ]; do
        arg="$1"
        case "$arg" in
            --subject)    [ $# -ge 2 ] || die "--subject requires a value"; subject="$2"; subject_set=1; shift 2 ;;
            --subject=*)  subject="${arg#*=}"; subject_set=1; shift ;;
            --body)       [ $# -ge 2 ] || die "--body requires a value"; body="$2"; body_set=1; shift 2 ;;
            --body=*)     body="${arg#*=}"; body_set=1; shift ;;
            --file)       [ $# -ge 2 ] || die "--file requires a value"; src_file="$2"; shift 2 ;;
            --file=*)     src_file="${arg#*=}"; shift ;;
            --from)       [ $# -ge 2 ] || die "--from requires a value"; from="$2"; shift 2 ;;
            --from=*)     from="${arg#*=}"; shift ;;
            --in-reply-to) [ $# -ge 2 ] || die "--in-reply-to requires a value"; reply_to="$2"; shift 2 ;;
            --in-reply-to=*) reply_to="${arg#*=}"; shift ;;
            --message-id) [ $# -ge 2 ] || die "--message-id requires a value"; message_id="$2"; shift 2 ;;
            --message-id=*) message_id="${arg#*=}"; shift ;;
            --push)       [ $# -ge 2 ] || die "--push requires a value"; push="$2"; push_set=1; shift 2 ;;
            --push=*)     push="${arg#*=}"; push_set=1; shift ;;
            --) shift; [ $# -eq 0 ] || die "unexpected positional argument: $1" ;;
            *) die "unknown argument: $arg" ;;
        esac
    done

    case "$push" in -*) die "--push must not start with '-'" ;; esac
    if [ "$push_set" = 1 ] && [ -z "$push" ]; then
        die "--push requires a non-empty remote"
    fi
    [ "$subject_set" = 1 ] || die "--subject is required"
    if [ "$body_set" = 1 ] && [ -n "$src_file" ]; then
        die "--body and --file are mutually exclusive"
    fi
    if [ "$body_set" = 0 ] && [ -z "$src_file" ]; then
        die "one of --body <text> or --file <path> is required"
    fi

    subject=$(printf '%s' "$subject" | tr '\n\r' '  ')
    valid_envelope "$subject" || die "invalid subject"
    [ -n "$from" ] || {
        gname=$(git config user.name 2>/dev/null || true)
        gmail=$(git config user.email 2>/dev/null || true)
        if [ -n "$gname" ] && [ -n "$gmail" ]; then from="$gname <$gmail>"
        elif [ -n "$gname" ]; then from="$gname"
        else from=unknown; fi
    }
    valid_envelope "$from" || die "invalid --from"
    [ -z "$reply_to" ] || valid_envelope "$reply_to" || die "invalid --in-reply-to"
    if [ -z "$message_id" ]; then
        message_id="msg-$(date +%s)-$$-$(od -An -N4 -tx1 /dev/urandom | tr -d ' \n')"
    fi
    valid_envelope "$message_id" || die "invalid --message-id"

    tmp=$(mktemp -d "${TMPDIR:-/tmp}/agent-msg.XXXXXX") || die "cannot create temp dir"
    trap 'rm -rf "$tmp"' EXIT HUP INT TERM

    if [ "$body_set" = 1 ]; then
        printf '%s\n' "$body" > "$tmp/body"
    else
        [ -f "$src_file" ] || die "no such file: $src_file"
        fbytes=$(wc -c < "$src_file" | tr -d ' ') || die "cannot stat $src_file"
        [ "$fbytes" -le "$MAX_BYTES" ] || die "message is $fbytes bytes; limit is $MAX_BYTES"
        cat -- "$src_file" > "$tmp/body" || die "cannot read $src_file"
    fi
    bytes=$(wc -c < "$tmp/body" | tr -d ' ')
    [ "$bytes" -le "$MAX_BYTES" ] || die "message is $bytes bytes; limit is $MAX_BYTES"
    nonnul=$(LC_ALL=C tr -d '\000' < "$tmp/body" | wc -c | tr -d ' ')
    [ "$bytes" = "$nonnul" ] || die "refusing a binary message (NUL byte)"

    # A body must end with exactly one newline: the blank line after it is what
    # separates the message from the envelope trailers.
    body_text=$(cat -- "$tmp/body")
    printf '%s\n' "$body_text" > "$tmp/body"
    # Only the final non-empty line can splice into the trailer block; refuse a
    # body that ends with something the envelope parser would read as a header.
    last_line=$(awk 'NF { line=$0 } END { print line }' "$tmp/body")
    # trailer keys are case-insensitive in git; match optional space before ':'
    if printf '%s\n' "$last_line" | grep -Eiq -- '^(from|to|message-id|reply-to)[[:space:]]*:'; then
        die "message body's last non-empty line looks like an envelope trailer (refusing splicing)"
    fi

    git rev-parse --git-dir >/dev/null 2>&1 || die "not inside a git repository"
    ZERO=$(object_zero)

    {
        printf 'message: %s\n\n' "$subject"
        cat -- "$tmp/body"
        printf '\n'
        printf 'From: %s\n' "$from"
        printf 'To: %s\n' "$agent"
        printf 'Message-ID: %s\n' "$message_id"
        if [ -n "$reply_to" ]; then printf 'Reply-To: %s\n' "$reply_to"; fi
    } > "$tmp/msg"

    ref="refs/inboxes/$agent"
    empty_tree=$(git mktree </dev/null) || die "cannot create the empty tree"

    # resolve the parent the new message must build on
    resolve_parent() {
        PARENT=""
        # the local ref is authoritative when it exists; otherwise read the
        # remote-tracking ref that the documented fetch refspec maintains.
        LOCAL_REF=$(git rev-parse -q --verify "$ref" 2>/dev/null || true)
        lt="$LOCAL_REF"
        [ -n "$lt" ] || lt=$(git rev-parse -q --verify "refs/remotes/origin/inboxes/$agent" 2>/dev/null || true)
        if [ -n "$push" ]; then
            if ! out=$(git ls-remote "$push" "$ref" 2>"$tmp/lsremote.err"); then
                cat "$tmp/lsremote.err" >&2
                die "cannot read remote $push"
            fi
            rt=$(printf '%s\n' "$out" | awk 'NR == 1 { print $1 }')
            if [ -n "$rt" ]; then
                git fetch -q --no-tags "$push" "+$ref:refs/inbox-msg/remote/inbox" \
                    || die "cannot fetch $ref from $push"
                rt=$(git rev-parse -q --verify "refs/inbox-msg/remote/inbox" 2>/dev/null || true)
            fi
            if [ -n "$lt" ] && [ -n "$rt" ] && [ "$lt" != "$rt" ]; then
                if git merge-base --is-ancestor "$lt" "$rt"; then
                    PARENT="$rt"
                elif git merge-base --is-ancestor "$rt" "$lt"; then
                    # the local inbox is ahead of the remote; build on it so
                    # the push fast-forwards instead of being refused.
                    PARENT="$lt"
                else
                    die "local $ref and the remote tip have diverged; refusing to drop unpublished messages"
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
        if [ -n "$PARENT" ]; then
            oid=$(git commit-tree "$empty_tree" -p "$PARENT" -F "$tmp/msg") || die "failed to build the message commit"
        else
            oid=$(git commit-tree "$empty_tree" -F "$tmp/msg") || die "failed to build the message commit"
        fi

        if [ -n "$push" ]; then
            if git push "$push" "$oid:$ref" >"$tmp/push.out" 2>"$tmp/push.err"; then
                # CAS on the local tip we resolved; never blind-write it.
                git update-ref "$ref" "$oid" "${LOCAL_REF:-$ZERO}" 2>/dev/null \
                    || warn "pushed, but could not fast-forward the local inbox ref (it moved concurrently)"
                printf '%s\n' "$oid"
                exit 0
            fi
            if grep -qE 'non-fast-forward|fetch first|stale info|cannot lock ref' "$tmp/push.err"; then
                attempt=$((attempt + 1))
                if [ "$attempt" -gt "$RETRIES" ]; then
                    cat "$tmp/push.err" >&2
                    die "push failed after $RETRIES retries (no force-push was attempted)"
                fi
                warn "inbox push lost a race; retry $attempt/$RETRIES"
                backoff "$attempt"
                continue
            fi
            cat "$tmp/push.err" >&2
            die "push failed"
        fi

        old="${LOCAL_REF:-$ZERO}"
        if uerr=$(git update-ref "$ref" "$oid" "$old" 2>&1); then
            printf '%s\n' "$oid"
            exit 0
        fi
        case "$uerr" in
            *"but expected"*|*"cannot lock ref"*) : ;;
            *) die "update-ref failed: $uerr" ;;
        esac
        attempt=$((attempt + 1))
        if [ "$attempt" -gt "$RETRIES" ]; then
            die "inbox update lost $RETRIES local races"
        fi
        warn "local inbox update lost a race; retry $attempt/$RETRIES"
        backoff "$attempt"
    done
}

cmd="${1:-}"
if [ $# -gt 0 ]; then shift; fi
case "$cmd" in
    send) cmd_send "$@" ;;
    read) cmd_read "$@" ;;
    -h|--help|help) usage ;;
    *) usage ;;
esac
