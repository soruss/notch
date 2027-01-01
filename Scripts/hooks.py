#!/usr/bin/env python3
"""Adds or removes the Notch Island hooks in Claude Code and Codex, and says
what is left for the person to do.

    hooks.py install     register the hooks (safe to run again)
    hooks.py uninstall   remove them, leaving everything else untouched
    hooks.py status      what was found on this Mac, and what is left to do

A copy of each file is saved to ~/.notch-island/backups before it is changed.
"""
import json
import os
import plistlib
import shutil
import subprocess
import sys
import textwrap
import threading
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

# --- What is on this Mac ----------------------------------------------------
# Each agent comes as a command for the terminal, as an app, or both. Both
# kinds of each read the same settings file, so one set of hooks covers them.

APP_FOLDERS = ["/Applications", os.path.join(HOME, "Applications")]
COMMAND_FOLDERS = [os.path.join(HOME, ".local", "bin"), "/opt/homebrew/bin", "/usr/local/bin",
                   os.path.join(HOME, ".npm-global", "bin"), os.path.join(HOME, ".bun", "bin")]
# Where the Codex app keeps its own copy of the codex command.
CODEX_IN_APP = ["Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex",
                "Contents/Resources/codex", "Contents/Resources/bin/codex", "Contents/MacOS/codex"]


def app(identifier, names):
    """The path of the installed app with this bundle identifier, or None."""
    for folder in APP_FOLDERS:
        for name in names:
            path = os.path.join(folder, name)
            try:
                with open(os.path.join(path, "Contents", "Info.plist"), "rb") as handle:
                    if plistlib.load(handle).get("CFBundleIdentifier") == identifier:
                        return path
            except Exception:
                continue
    return None


def command(name):
    """The path of this command, looking beyond PATH (an agent's shell often has a short one)."""
    path = shutil.which(name)
    if path:
        return path
    for folder in COMMAND_FOLDERS:
        path = os.path.join(folder, name)
        if os.path.isfile(path) and os.access(path, os.X_OK):
            return path
    return None


def found():
    """Where each thing is on this Mac; None for what isn't here."""
    return {
        "claude command": command("claude"),
        "claude app": app("com.anthropic.claudefordesktop", ["Claude.app"]),
        "codex command": command("codex"),
        # The Codex app has shipped under both names.
        "codex app": app("com.openai.codex", ["Codex.app", "ChatGPT.app"]),
    }


def present(agent, have):
    """Whether this agent is here: it has been run (its settings folder exists) or it is installed."""
    return os.path.isdir(os.path.dirname(TARGETS[agent]["path"])) or bool(have[f"{agent} command"] or have[f"{agent} app"])


# --- The hooks ---------------------------------------------------------------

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


def registered(agent):
    """Whether our hooks are in this agent's settings."""
    try:
        hooks = json.load(open(TARGETS[agent]["path"])).get("hooks", {})
        return any(is_ours(handler) for groups in hooks.values() for group in groups for handler in group.get("hooks", []))
    except Exception:
        return False


def update(agent, install, have):
    target = TARGETS[agent]
    path = target["path"]
    if not present(agent, have):
        print(f"  {agent}: not installed, skipped")
        return
    if install:
        # Installed but never run: its settings folder isn't there yet.
        os.makedirs(os.path.dirname(path), exist_ok=True)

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


# --- What is left to do -------------------------------------------------------

def codex_trust(have):
    """What Codex makes of our hooks: "trusted", "untrusted" (new to it),
    "modified" (changed since it trusted them), "off" (switched off in Codex),
    or None if it can't be asked.

    Codex skips a hook until its user has reviewed and trusted it, and only
    Codex knows whether they have. So this starts Codex's own app server for a
    moment and asks for its list of hooks. Nothing is changed."""
    codex = have["codex command"]
    if not codex and have["codex app"]:
        inside = [os.path.join(have["codex app"], path) for path in CODEX_IN_APP]
        codex = next((path for path in inside if os.path.isfile(path) and os.access(path, os.X_OK)), None)
    if not codex:
        return None

    try:
        server = subprocess.Popen([codex, "app-server"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=subprocess.DEVNULL, text=True)
    except OSError:
        return None
    replies = {}

    def read():
        for line in server.stdout:
            try:
                message = json.loads(line)
            except ValueError:
                continue
            if isinstance(message, dict) and "id" in message and ("result" in message or "error" in message):
                replies[message["id"]] = message

    threading.Thread(target=read, daemon=True).start()

    def send(message):
        server.stdin.write(json.dumps(message) + "\n")
        server.stdin.flush()

    def ask(number, method, params):
        send({"id": number, "method": method, "params": params})
        give_up = time.time() + 15
        while time.time() < give_up and number not in replies and server.poll() is None:
            time.sleep(0.05)
        return replies.get(number, {}).get("result")

    try:
        if ask(0, "initialize", {"clientInfo": {"name": "notch-island", "title": "Notch Island", "version": "2"}}) is None:
            return None
        send({"method": "initialized"})
        listing = ask(1, "hooks/list", {"cwds": [HOME]})
    except (OSError, ValueError):
        return None
    finally:
        server.terminate()
        try:
            server.wait(2)
        except subprocess.TimeoutExpired:
            server.kill()
    if not isinstance(listing, dict):
        return None

    ours = [hook for entry in listing.get("data", []) for hook in entry.get("hooks", []) if is_ours(hook)]
    states = {hook.get("trustStatus") for hook in ours}
    if not ours:
        return None
    if any(hook.get("enabled") is False for hook in ours):
        return "off"
    if states <= {"trusted", "managed"}:
        return "trusted"
    return "modified" if "modified" in states else "untrusted"


def say(text):
    print(textwrap.fill(" ".join(text.split()), 76, initial_indent="  ", subsequent_indent="  "))


def step(text):
    print(textwrap.fill(" ".join(text.split()), 76, initial_indent="    - ", subsequent_indent="      "))


def status():
    have = found()
    print()
    print("NEXT STEPS (if an agent ran this for you, it should show you all of these):")
    print()

    if not present("claude", have):
        say("Claude Code: not found on this Mac, so nothing was set up for it. If you install it later, run ./Scripts/install.sh again.")
    elif not registered("claude"):
        say("Claude Code: found, but the hooks aren't in ~/.claude/settings.json. Run ./Scripts/install.sh.")
    else:
        if have["claude command"] or not have["claude app"]:
            say("""Claude Code in the terminal: ready. The logo appears in the notch from your next prompt. If
                it doesn't in a session that was already open, restart that session.""")
            print()
        if have["claude app"]:
            say("""Claude app: nothing more to do. Its Code section reads the same settings as the terminal, so
                sessions there that run on this Mac should show too. So do project chats, while the app
                is open. Other cloud sessions, SSH sessions and ordinary chats don't.""")
        else:
            say("""Claude app: not installed. If you install it later there is nothing more to do: its Code
                section reads the same settings, so sessions there that run on this Mac should show too.""")
    print()

    if not present("codex", have):
        say("Codex: not found on this Mac, so nothing was set up for it. If you install it later, run ./Scripts/install.sh again.")
    elif not registered("codex"):
        say("Codex: found, but the hooks aren't in ~/.codex/hooks.json. Run ./Scripts/install.sh.")
    else:
        trust = codex_trust(have)
        if trust == "trusted":
            say("Codex: ready. You have already trusted the hooks, so the logo appears from your next message.")
        else:
            if trust == "off":
                say("Codex: ONE STEP IS LEFT. The hooks are switched off in Codex, so the island stays dark for it. Switch them back on:")
            elif trust == "modified":
                say("""Codex: ONE STEP IS LEFT. The hooks have changed since you trusted them, and Codex skips a
                    changed hook, without saying so, until you have reviewed it again:""")
            elif trust == "untrusted":
                say("""Codex: ONE STEP IS LEFT. Codex skips a new hook, without saying so, until you have
                    reviewed and trusted it, and you haven't yet. The island stays dark for Codex until you do:""")
            else:
                say("""Codex: ONE STEP MAY BE LEFT. Codex skips a new hook, without saying so, until you have
                    reviewed and trusted it. Whether you have couldn't be checked here. If the island stays
                    dark while Codex works:""")
            do = "switch every notch-hook entry on" if trust == "off" else "trust every notch-hook entry"
            if have["codex app"] or not have["codex command"]:
                step(f'Codex app: open Settings > Hooks (or click "Review hooks" above the message box) and {do}.')
            if have["codex command"] or not have["codex app"]:
                step(f"Codex in the terminal: run /hooks and {do}.")
            if trust:
                say("To see whether it took: python3 Scripts/hooks.py status")
        say("Only work Codex does on this Mac shows; cloud tasks don't run hooks.")
    print()


def main():
    if len(sys.argv) != 2 or sys.argv[1] not in ("install", "uninstall", "status"):
        sys.exit(__doc__)
    if sys.argv[1] == "status":
        status()
        return
    have = found()
    for agent in TARGETS:
        update(agent, sys.argv[1] == "install", have)


if __name__ == "__main__":
    main()
