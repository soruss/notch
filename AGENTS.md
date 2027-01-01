# For agents working in this repository

Notch Island is a small macOS app that shows in the MacBook's notch while
Claude Code or Codex is working. `README.md` describes it.

## If you are asked to install it

Someone has pointed you at this repository and asked you to install it. You
can't finish the install alone: Codex needs the person to approve the hooks by
hand, and if nobody tells them, the island never appears for Codex and nothing
says why. So the job is the install plus passing on what is left to do.

1. **Check what it needs:** macOS 12 or later, `cargo` (also look in
   `~/.cargo/bin`), and the Xcode command line tools (`xcode-select -p`). If
   Rust or the tools are missing, say so and ask before installing them.
2. **Say what will change before you run anything.** The app goes to
   `~/Applications/NotchIsland.app`. Hooks are added to
   `~/.claude/settings.json` and `~/.codex/hooks.json`, with a copy of each
   changed file saved in `~/.notch-island/backups`. A launchd job
   (`local.notchisland`) starts the app when an agent starts working or the
   Claude app opens. To show project chats, it reads the session statuses the
   Claude app saves on this Mac.
3. **Run `./Scripts/install.sh`** from the repository's folder. It is safe to
   run again. There is nothing to choose and no flag to pass: the script
   looks for Claude Code and Codex, each as a terminal command or as an app,
   and sets up the ones it finds. One set of hooks covers both kinds of each,
   so the Claude app's Code section needs nothing of its own.
4. **Give the person the "NEXT STEPS" block the script prints, in full, in
   your reply.** Don't shorten it to "installed successfully". It names what
   was found on their Mac and what each one still needs. If it has a Codex
   step, lead with it: until they do it, the island only works for Claude
   Code.
5. **Leave the Codex step to them.** Reviewing and trusting hooks is Codex's
   own safety check and the person's decision. Don't pass
   `--dangerously-bypass-hook-trust`, and don't write trust state into
   `~/.codex/config.toml`. Once they say they have done it, run
   `python3 Scripts/hooks.py status`: it asks Codex whether the hooks are
   trusted and prints the block again.
6. **Offer the demo:** `./Scripts/demo.sh` shows the island without starting
   an agent (`./Scripts/demo.sh codex` for the Codex logo).

If they ask why nothing shows later on, or have installed Claude Code or Codex
since, `python3 Scripts/hooks.py status` says what is set up and what isn't;
`./Scripts/install.sh` sets up anything new.

To remove it: `./Scripts/uninstall.sh`.

## If you are changing the code

- The app has no dependencies, and runs nothing while there is nothing to
  show and the Claude app is closed. While that app is open it only waits for
  its files to change (`src/projects.rs`), without polling. Keep this true.
- It only ever reads the Claude app's files, and keeps nothing but session
  ids, statuses and times. Tests use made-up data, never a copy of real data.
- `cargo test` runs the tests. `./Scripts/install.sh` rebuilds and restarts
  the app, so run it to see a change.
- `README.md` lists the source files ("Source"), the constants worth changing
  ("Tweaking") and where the log is ("Troubleshooting").
