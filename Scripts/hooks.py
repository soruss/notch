#!/usr/bin/env python3
"""Adds or removes the Notch Island hooks in Claude Code and Codex.

    hooks.py install     register the hooks (safe to run again)
    hooks.py uninstall   remove them, leaving everything else untouched

A copy of each file is saved to ~/.notch-island/backups before it is changed.
"""
import json
import os
import shutil
import sys
import time

HOME = os.path.expanduser("~")
HOOK = os.path.join(HOME, ".notch-island", "bin", "notch-hook")
BACKUPS = os.path.join(HOME, ".notch-island", "backups")

# Which lifecycle events the island listens to, per agent.
TARGETS = {
    "claude": {
        "path": os.path.join(HOME, ".claude", "settings.json"),
        "events": ["UserPromptSubmit", "PreToolUse", "PostToolUse", "PostToolUseFailure",
                   "PermissionRequest", "Notification", "Stop", "StopFailure", "SessionEnd"],
    },
    "codex": {
        "path": os.path.join(HOME, ".codex", "hooks.json"),
        "events": ["UserPromptSubmit", "PreToolUse", "PostToolUse", "PermissionRequest",
                   "Stop", "Interrupt", "SessionEnd"],
    },
}
# These fire as the agent is leaving, so they run in the foreground with a
# short timeout; everything else runs in the background and never holds the
# agent up.
FOREGROUND = {"SessionEnd", "Interrupt"}


def is_ours(handler):
    return "notch-hook" in str(handler.get("command", ""))


def strip(hooks):
    """Removes our handlers, then any groups and events left empty by that."""
    for event in list(hooks):
        groups = hooks[event]
        if not isinstance(groups, list):
            continue
        kept = []
        for group in groups:
            handlers = group.get("hooks") if isinstance(group, dict) else None
            if not isinstance(handlers, list):
                kept.append(group)
                continue
            remaining = [h for h in handlers if not (isinstance(h, dict) and is_ours(h))]
            if remaining:
                kept.append({**group, "hooks": remaining})
        if kept:
            hooks[event] = kept
        else:
            del hooks[event]


def update(agent, install):
    target = TARGETS[agent]
    path = target["path"]
    if not os.path.isdir(os.path.dirname(path)):
        print(f"  {agent}: not installed, skipped")
        return

    exists = os.path.exists(path)
    if not exists and not install:
        print(f"  {agent}: nothing to remove")
        return
    before = open(path).read() if exists else ""
    config = json.loads(before) if before.strip() else {}

    hooks = config.get("hooks")
    if not isinstance(hooks, dict):
        hooks = {}
    strip(hooks)
    if install:
        for event in target["events"]:
            handler = {"type": "command", "command": f"{HOOK} {agent}"}
            if event in FOREGROUND:
                handler["timeout"] = 2
            else:
                handler["async"] = True
            hooks.setdefault(event, []).append({"hooks": [handler]})

    if hooks:
        config["hooks"] = hooks
    else:
        config.pop("hooks", None)

    after = json.dumps(config, indent=2, ensure_ascii=False) + "\n"
    if after == before:
        print(f"  {agent}: already up to date")
        return
    if not config and not install:
        if exists:
            os.remove(path)  # the file held nothing but our hooks
        print(f"  {agent}: removed {path}")
        return

    if exists:
        os.makedirs(BACKUPS, exist_ok=True)
        backup = os.path.join(BACKUPS, f"{agent}-{time.strftime('%Y%m%d-%H%M%S')}-{os.path.basename(path)}")
        shutil.copy2(path, backup)
    temporary = path + ".notch-island.tmp"
    with open(temporary, "w") as handle:
        handle.write(after)
    if exists:
        shutil.copymode(path, temporary)
    os.replace(temporary, path)
    print(f"  {agent}: {'installed in' if install else 'removed from'} {path}")


def main():
    if len(sys.argv) != 2 or sys.argv[1] not in ("install", "uninstall"):
        sys.exit(__doc__)
    for agent in TARGETS:
        update(agent, install=sys.argv[1] == "install")


if __name__ == "__main__":
    main()
