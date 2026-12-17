#!/bin/sh
# Plays a pretend agent run through the real hook path, so you can watch the
# island without starting an agent:
#
#   ./Scripts/demo.sh                 one session
#   ./Scripts/demo.sh several         three at once, with numbers
#   ./Scripts/demo.sh codex           either, as Codex
#
# The checkmark at the end waits for you to come back to this terminal. Since
# you are already in it, it clears after a moment; switch to another app while
# the demo runs to see it wait.
set -eu

AGENT=claude
SEVERAL=no
for argument in "$@"; do
    case "$argument" in
        claude|codex) AGENT="$argument" ;;
        several) SEVERAL=yes ;;
        *) echo "usage: $0 [claude|codex] [several]" >&2; exit 1 ;;
    esac
done

HOOK="$HOME/.notch-island/bin/notch-hook"
[ -x "$HOOK" ] || { echo "Run ./Scripts/install.sh first." >&2; exit 1; }

# send <session> <event>
send() {
    printf '{"hook_event_name":"%s","session_id":"demo-%s"}' "$2" "$1" | "$HOOK" "$AGENT"
}

if [ "$SEVERAL" = no ]; then
    echo "working…";            send 1 UserPromptSubmit;   sleep 4
    echo "waiting on you…";     send 1 PermissionRequest;  sleep 3
    echo "working again…";      send 1 PostToolUse;        sleep 3
    echo "finished";            send 1 Stop
    exit 0
fi

echo "one session working…";                   send 1 UserPromptSubmit;   sleep 3
echo "a second starts: numbers appear…";       send 2 UserPromptSubmit;   sleep 3
echo "and a third…";                           send 3 UserPromptSubmit;   sleep 3
echo "2 finishes: its number becomes a check"; send 2 Stop;               sleep 3
echo "3 is waiting on you…";                   send 3 PermissionRequest;  sleep 3
echo "3 is working again…";                    send 3 PostToolUse;        sleep 2
echo "1 finishes…";                            send 1 Stop;               sleep 3
echo "3 finishes: the check moves to the logo"; send 3 Stop
