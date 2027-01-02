# Notch Island

A Dynamic Island for the MacBook Pro notch. While a Claude Code or Codex agent
is working, a black island slides out from the left side of the notch with the
agent's logo on it. When the agent finishes, a green checkmark pops onto the
corner of the logo and stays there until you go and look.

| On the logo's corner | Meaning |
| --- | --- |
| Nothing | The agent is working |
| Amber dot | The agent is waiting on you (a permission prompt or a question) |
| Green check | The turn has finished |
| Red cross | The turn ended on an error |

**The checkmark waits for you.** It stays in the notch until you switch to the
app the session is running in (Ghostty, Terminal, VS Code, …), then the island
slides back in. If you were already in that app when the turn finished, it
shows for a couple of seconds and goes. If that app was in front but you had
stepped away (the screen was locked, or nothing had been touched for 15
seconds), it waits until you are back and then shows for a couple of seconds.

**Several sessions get numbers.** As soon as a second session is running, a
second island slides out on the right of the notch with a number for each:
`1 2 3`. A number turns into a green check when its session finishes (amber
while it waits on you, a red cross if it failed). When the last one finishes,
the numbers fold away and the check moves to its usual place on the logo. With
one session there are no numbers at all.

**Project chats show too.** A project's main chat and its threads run in the
cloud, but while the Claude app is open the island follows what that app saves
about them. A whole project counts as one session, like a terminal session with
its subagents: the main chat, every thread, and any session a thread runs on
this Mac. It is working while any part of it is, and gets one mark once all of
it has finished, which clears when you come back to the Claude app. See
"Project chats" below for the details and for what this can't see.

With Claude Code and Codex running at once, both logos sit side by side.

**Only turns you asked for light it up.** Claude Code also starts turns by
itself: a scheduled job or `/loop` wake-up firing, or an hourly check-in on a
goal or on background work. Those never show, and neither does compacting a
conversation. A turn that follows up a background task you started does show,
since that is your work finishing. If a hidden turn stops to ask your
permission, it shows from then on, so you aren't left waiting on something you
can't see.

## How light it is

- **Nothing runs when there is nothing to show and the Claude app is closed.**
  macOS starts the app when an agent's first event arrives (about a tenth of a
  second) and the app quits 30 seconds after the island hides.
- **While the Claude app is open** this app stays running too, because only
  something that is listening can notice a project chat. It asks macOS to say
  when the Claude app's files change and sleeps in between: no timer, no
  polling, a few milliseconds of work each time the Claude app saves (about
  once a minute), and under 20 MB of memory. It quits after the Claude app does.
- **While an agent works** the app uses about 10 MB of memory and no measurable
  CPU: the island is a still image until something changes, plus one check a
  second for agents that were interrupted or killed.
- **While a checkmark waits for you** the app does nothing at all. macOS tells
  it when you switch apps; there is no timer and no polling. The one exception
  is a turn that finished in the front app while you were away from the
  keyboard: nothing announces your return, so the app asks every two seconds
  how long ago the keyboard or mouse was last touched.
- **The app is a 440 KB binary** written in Rust with no dependencies. It talks
  to AppKit and Core Animation directly.
- **Each hook call takes about 2 ms** and never blocks the agent.
- **The logo appears a tenth to a fifth of a second after you send a prompt.**
  That is how long Claude Code takes to note who sent it; the app looks at the
  end of the transcript every 50 ms until it does.

## Install

It needs a Mac on macOS 12 or later, [Rust](https://rustup.rs) and the Xcode
command line tools (`xcode-select --install`).

```sh
git clone https://github.com/soruss/notch.git
cd notch
./Scripts/install.sh
```

This:

- builds the app and copies it to `~/Applications/NotchIsland.app`
- looks for Claude Code and Codex on your Mac, as a terminal command or as an
  app, and adds hooks for the ones it finds to `~/.claude/settings.json` and
  `~/.codex/hooks.json` (a copy of any file it changes is saved in
  `~/.notch-island/backups`)
- registers the app with launchd (`~/Library/LaunchAgents/local.notchisland.plist`)
  so it starts whenever an agent or the Claude app does
- prints what it found and what, if anything, is left for you to do

### What it works with

| Where the agent runs | In the notch? |
| --- | --- |
| Claude Code in a terminal | Yes |
| The Claude app's Code section, in a session on your Mac | Yes: the app reads the same settings as the terminal, so there is nothing extra to set up |
| Codex, as the app or in a terminal | Yes, once you have trusted its hooks (below) |
| Project chats in the Claude app: the main chat and its threads | Yes, while the Claude app is open, with the limits under "Project chats" |
| Other cloud sessions, and SSH sessions | No: they don't run on your Mac |
| Ordinary chats in the Claude or ChatGPT apps | No: only the coding agents report in |

Other agents aren't supported.

### After installing

It doesn't all work straight away: Codex needs one step from you. The script
says so when it finishes, and `python3 Scripts/hooks.py status` says it again
whenever you ask.

**Claude Code: nothing to approve.** The logo appears in the notch from your
next prompt. If it doesn't in a session that was already open, restart that
session. The same hooks cover the Claude app's Code section, whether the app
is installed now or later.

**Codex: one step.** Codex skips a new hook, without saying so, until you have
reviewed and trusted it, so the island stays dark for Codex until you do this:

- **Codex app:** open Settings → Hooks (or click "Review hooks" above the
  message box) and trust every `notch-hook` entry (there are seven).
- **Codex in a terminal:** run `/hooks` and trust them.

Then `python3 Scripts/hooks.py status` asks Codex whether it took. Only work
Codex does on your Mac shows; cloud tasks don't run hooks.

If you install Claude Code or Codex after Notch Island, run
`./Scripts/install.sh` again.

To watch it without starting an agent:

```sh
./Scripts/demo.sh            # one session
./Scripts/demo.sh several    # three at once, with numbers
```

Add `codex` to either to see the Codex logo. Switch to another app while the
demo runs to see the checkmark wait for you.

### Installing with an agent

You can point Claude Code, Codex or another coding agent at this repository
and ask it to install Notch Island. [`AGENTS.md`](AGENTS.md) tells it what to
do: check what the install needs, say what it will change, run the script, and
then give you what the script printed in full. The script works out what is on
your Mac, so the agent has nothing to choose. It can't do the Codex step for
you, so if your agent only says "installed", read "After installing" yourself.

## Uninstall

```sh
./Scripts/uninstall.sh
```

Removes the launchd job, the app and the hooks, and leaves the rest of your
Claude Code and Codex settings as they were.

## How it works

```
Claude Code / Codex  ──hook──▶  notch-hook  ──unix socket──▶  NotchIsland.app
```

- **Hooks.** Both agents run a command on lifecycle events (prompt submitted,
  tool used, permission requested, turn stopped, …). The hooks run in the
  background, so they never hold the agent up.
- **`notch-hook`** (`src/hook.rs`) reads the hook's JSON and forwards the event
  name, session id, transcript path, the id Claude Code gave the prompt and
  whether agents it started are still at work. It never forwards prompts or tool output, and prints nothing.
- **launchd** owns the socket (`~/.notch-island/island.sock`). A message
  arriving while the app isn't running starts it.
- **`NotchIsland.app`** (`src/app`) tracks each session and draws the island in
  a click-through window above the menu bar.
- **Knowing you've looked.** The app finds the app each agent runs in by
  walking up from the agent's process to the first one with a Dock icon, and
  macOS notifies it when the front app changes. It needs no permissions for
  this and can't see which window or tab you are in, so coming back to the
  terminal clears the checks of every session in that terminal. A session with
  no app above it (inside tmux, or started by a background service) clears
  when any terminal or editor comes to the front.

**Telling your turns from Claude Code's own.** The hook for a scheduled job
looks exactly like the hook for a prompt you typed. What differs is the record
Claude Code writes in the session transcript a moment later: it carries
`"turnOrigin":"scheduled"` for a scheduled job or wake-up, and a `source`
ending in `-checkin` for a check-in. So the app holds each new prompt back
until that record turns up (for a second at most, then it shows the prompt
anyway), and every later event of the turn carries the same prompt id, which
is how the rest of a hidden turn stays hidden, even if the app was restarted
part-way through it. A hidden turn's hooks still wake the app; it shows
nothing and quits again 30 seconds after the last of them. These labels
aren't a documented interface either: if a future Claude Code drops them,
such turns go back to showing, and nothing else breaks.

### Project chats

The Claude app keeps a copy of each project it has open in its browser
database, `~/Library/Application Support/Claude/IndexedDB`. The copy includes
each session's status. The island reads the newest entries of that database's
log as they are written. It never writes there, needs no macOS permission, and
keeps only session ids, statuses and times. Of a message it looks at who posted
it and when; what it says is skipped over and never kept or logged.

A project gets one place in the notch, whatever it has going:

- It turns **amber while something is running** only if a part has stopped for
  your permission or an answer.
- Once everything has finished, it shows **how the last part to finish did**: a
  check, a red cross, or amber if that reply needs something from you.
- Work passes from part to part, a second or two after the last one ended. So
  the mark waits until 5 seconds after the end, or 45 if it was a session on
  this Mac that finished last: its thread then picks up from it, and the Claude
  app takes a while to save that.
- **A session on this Mac** is matched to its project by id. The Claude app
  saves which session each thread has, and which one a thread in the cloud
  started on your Mac, and Claude Code's status file (`~/.claude/sessions`)
  says which session that is.
- **Until the Claude app has saved that**, up to a minute after it starts, a
  session that runs in the Claude app with Remote Control on is counted with the
  project that is showing. If it turns out to be another project's, it moves
  there. One you turned Remote Control on for yourself, outside any project, is
  counted with the project too while one shows, since nothing saved says that it
  isn't part of it. Sessions in a terminal, and ones without Remote Control, get
  a number of their own, and so do two projects.
- **Agents in the background count.** If a session on this Mac ends its turn
  while subagents, workflows, teammates or cloud sessions it started are still
  at work, its project goes on working until the turn that follows them up has
  ended, or for 15 minutes without news of them. Shell commands (a server, say),
  monitors and MCP tasks left running don't hold the mark back.

It can only be as good as what the Claude app saves:

- **A turn you start by sending a message** shows within a few seconds if the
  app hasn't saved in the last minute. It often saves no more than once a
  minute, so otherwise the logo can be up to a minute late, and a short turn
  that falls between two saves shows only its checkmark. The checkmark can be
  up to a minute late too.
- **A turn the main chat starts by itself**, when a thread reports back to it,
  is only noticed if the Claude app comes to the front while it is going on.
  Its end may not be noticed at all, so the logo goes after a minute and a half
  without news.
- **Threads** are followed whether or not the Claude app is in front, but not
  faster than it saves: both the logo and the checkmark can be up to a minute
  late, and a turn shorter than that can be missed until it posts a message.
- **A project you haven't opened** in the Claude app isn't saved, so it can't
  show.
- **If the Claude app stops following a project** part-way through a turn, the
  logo goes after 15 minutes without news.

This isn't a documented interface. A save that can't be read is passed over. If
that happens five times in a row, a future Claude app has probably changed the
format: `island.log` says so and project chats stop showing until the Claude app
is reopened, while everything else goes on as before. A session that runs on your Mac
reports through its hooks, not through what the Claude app saves.

### Turns that end without a hook

Two things end a turn without firing a hook, so the app watches for them itself,
once a second while an agent is working:

- **Stopping Claude with Escape.** Part-way through a reply, Claude Code notes
  the interruption in the session transcript. Before the reply has begun it
  notes nothing, but its own status file for the session
  (`~/.claude/sessions/<pid>.json`) goes from busy to idle, and going idle
  without a "finished" event means the turn was stopped. That file isn't a
  documented interface; if a future Claude Code changes it, this case goes
  back to leaving the logo up until your next prompt, and nothing else breaks.
- **An agent process that exits or is killed.**

Either way the island slides back in with no checkmark.

A checkmark also goes if there is nothing to come back to: the terminal it
belongs to has quit. A one-shot run (`claude -p`) keeps its checkmark after the
process exits, until you return to the terminal you ran it from.

On a display without a notch (lid closed, external monitor) the island becomes a
small tab hanging from the top-centre of the main screen, with the numbers
beside the logo.

## Source

| Path | What it is |
| --- | --- |
| `src/store.rs` | Turns hook events, and where you are looking, into what the island shows |
| `src/projects.rs` | Reads what the Claude app saved about its project chats, and turns it into turns |
| `src/json.rs` | A small JSON reader that skips what it doesn't need |
| `src/process.rs` | Looks up a process's parent |
| `src/hook.rs` | The `notch-hook` helper |
| `src/app/island.rs` | The window, its layers and the animations |
| `src/app/watch.rs` | Which app each agent runs in, and which app is in front |
| `src/app/claude_app.rs` | Watches the Claude app's files while it is open |
| `src/app/logos.rs` | The Claude and Codex logos |
| `src/app/ffi.rs` | The system calls the app uses, declared by hand |
| `src/app/main.rs` | Start-up, the event loop and quitting when idle |
| `Scripts/hooks.py` | Finds Claude Code and Codex, adds or removes the hooks, and says what is left to do |

`cargo test` runs the tests for the session logic, the project reader and the
JSON reader.

## Troubleshooting

- Nothing shows for Codex, or for an agent you installed after Notch Island:
  `python3 Scripts/hooks.py status` says what it found and what is left to do.
- `~/.notch-island/island.log` records every session change, when a finished
  session was seen, what the island showed, and each turn it didn't show
  because Claude Code began it itself.
- A checkmark that won't go away: switch to the terminal the session ran in.
  If it ran somewhere unusual, quitting the session or the app clears it, as
  does `launchctl kickstart -k gui/$(id -u)/local.notchisland`.
- `~/Applications/NotchIsland.app/Contents/MacOS/NotchIsland --selftest <dir>`
  opens the real window over the notch, walks it through every state and saves
  what it drew to `<dir>`.
- Restart the app: `launchctl kickstart -k gui/$(id -u)/local.notchisland`

## Tweaking

Sizes and colours are constants at the top of `src/app/island.rs`; `NOTCH_GAP`
is how close the logo sits to the notch. In
`src/store.rs`, `DONE_HOLD` is how long a checkmark shows when you are already
looking at its app, and `MAX_NUMBERS` is how many sessions get a number (nine;
more than that still run, without one); `SCHEDULED` and `CHECK_IN` name the
turns that stay hidden. In `src/app/watch.rs`, `PRESENT_WITHIN`
is how recently you must have touched the computer to count as there, and
`TERMINALS` lists the apps that count as "a terminal" for sessions whose own
app can't be found. `REPORT_EXPIRES` and `UNFOLLOWED_EXPIRES` in
`src/store.rs` are how long a project chat counts as working without news of it, and `HANDOVER`
and `REPORT_HANDOVER` how long a project's mark waits. How long
the app lingers before quitting is `IDLE_EXIT` in `src/app/main.rs`. Re-run
`./Scripts/install.sh` after a change.
