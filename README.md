# Tachi Noti

<img src="assets/tachi.png" width="160" align="right" alt="Tachi, a Border Collie in a butler's tailcoat">

Native macOS and Windows notifications for [Claude Code](https://code.claude.com) hooks, delivered by **Tachi** — a Border Collie butler who watches your sessions so you don't have to. A single fast Rust binary, zero runtime dependencies.

## Meet Tachi

Tachi is a sharp-eyed Border Collie in a tailcoat and bow tie. Herding is in his blood; these days the flock is your Claude Code sessions. He keeps quiet while you're at the terminal — a good butler never interrupts — but the moment you wander off and something needs you, he pads over with a discreet announcement: the task is done, or Claude is waiting on your word. One session, one notification; he tidies up after himself.

His portrait rides along inside the binary, so every notification arrives with his face on it:

<img src="assets/tachi-head.png" width="64" alt="Tachi's notification thumbnail — a close-up of his face">

## What he announces

- **Task complete** (`Stop`) — repo name, `repo @ branch` subtitle, Claude's last reply (truncated), elapsed time, with a sound of your choosing — including **Tachi's own woof** (embedded in the binary, auto-installed to `~/Library/Sounds/TachiBark.aiff`). Pick it from the tachi-bar menu (Completion Sound) or set it in config.
- **Needs your input** (`Notification`: permission prompt / idle) — the prompt message, Basso sound, so you can tell "done" from "waiting" by ear.
- **Focus suppression** — no notification when the terminal/IDE hosting the session is already frontmost. (A butler doesn't announce guests you're already talking to.)
- **Click-to-focus** — clicking the notification activates the right app (requires `terminal-notifier`). For VS Code-family apps (VS Code, Cursor, Antigravity, Windsurf, …) it focuses the exact window that has the session's project folder open, even with multiple windows of the same app.
- **Notification history** — every announcement is logged; `tachi-noti log` shows what you missed.

## Tachi Bar — the menu bar kennel

`tachi-bar` is an optional, tiny (~2 MB) menu bar companion that watches every live Claude Code session at once:

- Sessions **grouped by repo root** of the project they were opened in (`CLAUDE_PROJECT_DIR`, so a `cd` into another repo mid-session doesn't move them; worktrees get their own groups), each row carrying a native tinted status dot, with the elapsed time ticking live while the menu is open. The semantics are strict: **green = working, yellow = blocked on you, gray = turn finished (free capacity)**. Claude Code's `idle_prompt` ("you haven't replied for a minute") is deliberately ignored — a finished session is spare capacity, not a blocker, and letting it turn yellow made every session scream for attention.
- Yellow rows say **what** they're blocked on: `plan ready?` (ExitPlanMode approval), `question?` (AskUserQuestion), `permission · <command>` (the exact command inline, full text on hover). Permission detection uses the `PermissionRequest` hook (fires only when a dialog actually appears, so auto-allowed tools never show as waiting).
- The menu bar shows a dog symbol with at-a-glance counts like `🐕 ●1 ●2 ●3` — waiting first (it needs you), then running, then idle (so spare sessions register without opening the menu); just the dog when no sessions exist. Stale "running" sessions that died without cleanup are demoted automatically so the counts stay honest. Each session records its Claude process pid, and the bar reaps sessions whose process is gone — quitting the IDE (which never fires `SessionEnd`) removes its sessions from the menu within seconds instead of leaving 12-hour ghosts.
- **Click a session to jump to its exact IDE window** (same window-precise focus as the notifications).
- **Memory and CPU per session**: each row ends with what the session is using, e.g. `767 MB · 34%` (CPU appears from 10%; 100% = one core), summed over its agent process and everything started under it (builds, tests, dev servers), and gets a ⚠ from 1.5 GB or 200% CPU. A **Top processes** submenu lists the five biggest processes on the machine by memory and by CPU, naming the session for those that belong to one, so you can tell whether a slow machine is a session's fault at all. Sampled every 10 seconds; the bar only displays, it never stops anything. Processes of other users and the system (such as `WindowServer`) are not visible to it.
- A **Usage section** with your official Claude Code rate-limit numbers — 5-hour and weekly utilization with reset countdowns — plus a red ⚠ in the menu bar title when either window crosses `usage_alert_pct` (default 80, 0 to disable). The data comes from Claude Code's own statusLine payload: `tachi-noti install` puts a tiny capture stage (`tachi-noti statusline --chain '<your original statusline>'`) at the front of your statusLine pipeline — your existing statusline keeps rendering, zero network calls, no OAuth-token shenanigans (Anthropic's ToS bans third-party use of those, and the unofficial endpoint is blocked anyway). Transcript-based estimators were rejected too: their token counts are off by 46–100×. Pro/Max only — API-key accounts get no `rate_limits` payload.
- A "Recent notifications" submenu (last 5), **two sound pickers** — Completion Sound (Stop) and Attention Sound (permission / question / plan) — listing Tachi's bark, your own `~/Library/Sounds`, every system sound, or silent (plays a preview on selection and persists to config), a Launch-at-Login toggle, a **Restart Tachi Bar** item (fully reloads the launchd agent — bootout + bootstrap — so restarting still works after the binary was replaced by `cargo install`; without the agent it hands over to a fresh copy), and Quit.

To see the current model and the same numbers inside Claude Code as well, add the optional status line script: see [Model and usage line in Claude Code](#model-and-usage-line-in-claude-code).

No daemon, no IPC: the hooks write tiny per-session state files under `~/Library/Application Support/tachi-noti/state/` (`%APPDATA%\tachi-noti\state\` on Windows), and the bar re-reads them every 2 seconds.

```sh
cargo install --git https://github.com/AhChao/tachi-noti --locked --features bar   # tachi-noti + tachi-bar
tachi-bar                               # run it
tachi-bar install-agent                 # optional: start at login (launchd)
tachi-bar install-app                   # optional: "Tachi Bar.app" in ~/Applications, launchable from Spotlight
                                        # (a Spotlight launch hands off to the launchd agent when one is installed)
```

## Install

Supported: macOS and Windows 10/11 (for Windows, follow [the Windows steps](#windows) instead). Linux is not supported. You need a Rust toolchain ([rustup](https://rustup.rs)); nothing else has to be cloned, `cargo` fetches the source itself. Installing from a clone works the same with `--path .` in place of `--git <url>`.

```sh
cargo install --git https://github.com/AhChao/tachi-noti --locked
tachi-noti install       # adds hooks to ~/.claude/settings.json (backs up first)
tachi-noti test          # fire a sample notification
```

Restart your Claude Code session to pick up the hooks. `tachi-noti install --scope project` writes to `./.claude/settings.json` instead. `tachi-noti uninstall` removes only tachi-noti's entries.

### Notification backend

tachi-noti auto-detects the best available backend:

1. **terminal-notifier** (`brew install terminal-notifier`) — grouping (one notification per session, replaced in place), click-to-focus, and Tachi's portrait on the notification.
2. **osascript** — built into macOS, always works. Notifications are attributed to "Script Editor"; on first use macOS asks for notification permission (System Settings → Notifications → Script Editor). No custom image on this backend.

## Windows

Windows 10/11 is supported natively: the same hooks, the same state files, WinRT toasts instead of macOS notifications, and a system-tray icon instead of the menu bar item. Toasts stay in the Notification Center (Win+N), so anything you missed is still there; the tray menu's "Recent notifications" shows the last five as well.

### Windows install, step by step

Run these in **PowerShell** (not Git Bash: Git Bash waits for `tachi-bar` to exit, and the tray never exits). Every step is per user and needs no admin rights, except installing the C++ build tools in step 1, which shows one Windows permission prompt.

1. **Build tools** (skip what you already have; `rustc --version` and `cargo --version` tell you):

   ```powershell
   winget install -e --id Rustlang.Rustup
   winget install -e --id Microsoft.VisualStudio.2022.BuildTools --override "--passive --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
   ```

   Then open a **new** PowerShell window so `cargo` is on the PATH. rustup's default toolchain on Windows is already the MSVC one (`stable-x86_64-pc-windows-msvc`), which is what the build needs; the C++ build tools supply its linker.

2. **Build and install** both programs into `%USERPROFILE%\.cargo\bin` (takes a few minutes the first time):

   ```powershell
   cargo install --git https://github.com/AhChao/tachi-noti --locked --features bar
   ```

3. **Wire it up.** `install` records where the programs live, so run it after step 2 and again if you ever move them:

   ```powershell
   tachi-noti install          # Claude Code hooks + statusLine, and the "Tachi" notification identity
   tachi-bar install-agent     # start the tray at login, and make notification clicks open through the tray
   Start-Process tachi-bar     # start the tray now (later it starts by itself at login)
   tachi-noti test             # a sample notification from Tachi should appear
   tachi-noti doctor           # checks the setup, see below
   ```

   In the `doctor` output, the three `registration:` lines should read `registered`, `present`, and a URL protocol pointing at `tachi-bar.exe activate`. If any says `not registered` or `missing`, run `tachi-noti register`.

4. **Restart Claude Code** (close every session and start a new one) so it loads the hooks.

Claude Code itself must be installed with its Git for Windows, as its own installer requires. Claude Code runs hook and statusLine commands through Git Bash, so the installed command paths use forward slashes (`C:/Users/you/.cargo/bin/tachi-noti.exe hook`).

To remove it again: `tachi-bar uninstall-agent`, `tachi-noti uninstall`, `tachi-noti unregister`, then `cargo uninstall tachi-noti`.

### What install changes on Windows

What `install` registers, all per user under HKCU (no admin, nothing outside your profile):

- `HKCU\Software\Classes\AppUserModelId\TachiNoti.Tachi` — the toast identity (display name "Tachi" and Tachi's portrait), so notifications are attributed to Tachi, not to PowerShell.
- `%APPDATA%\Microsoft\Windows\Start Menu\Programs\Tachi.lnk` — the Start menu entry carrying the same AppUserModelID; Windows requires it before an unpackaged desktop app may raise toasts.
- `HKCU\Software\Classes\tachi-noti` — the `tachi-noti://` URL protocol a toast click launches (`tachi-bar.exe activate <uri>`, or `tachi-noti.exe` when the tray isn't built).

`tachi-noti unregister` removes exactly those three; `tachi-noti doctor` shows their state. If you build tachi-bar after running `tachi-noti install`, run `tachi-bar install-app` (or `install-agent`) once so the Start menu entry and the click target move to tachi-bar.exe, which has no console window.

Differences from macOS, by design of the platform:

- **Host app** is the executable that owns the session's window (`Code.exe`, `WindowsTerminal.exe`, …), found by walking the process tree; there is no bundle id.
- **Exact window**: when you submit a prompt, the window you typed into is recorded with the session. Clicking a toast or a tray row raises that window, even with several windows of the same terminal or IDE open, and focus suppression only skips a notification when that very window is in front. A stale handle falls back to the macOS behaviour (VS Code-family apps get the project folder, other apps their most recent window).
- **Sounds** are `.wav` names from `%WINDIR%\Media` (defaults: `Windows Notify System Generic` for completion, `Windows Exclamation` for attention) or `TachiBark`. Toasts are shown silent and tachi-noti plays the file itself, because Windows does not let an unpackaged app give a toast a custom sound; an unknown name plays Windows' default notification sound.
- **Tray**: Tachi's face with a dot for the most urgent session (yellow waiting, green running, gray idle) and a red dot for the usage alert; hover for the counts. Windows menus cannot update while open or show per-row tooltips, so row labels refresh when the menu is reopened and permission rows carry their command hint inline.
- **CPU and memory**: memory is private bytes (macOS shows the physical footprint), so don't compare the two systems' numbers. Windows has no supported way to read another process's environment, so a background process that was already detached before the tray saw it is listed without its session.
- **Bringing a window forward**: Windows only lets the app the user last interacted with take the foreground. A toast or tray click qualifies; if Windows still refuses, the target window flashes in the taskbar instead.

## Model and usage line in Claude Code

Optional. `contrib/statusline/context-usage.sh` prints one line at the bottom of Claude Code (and of the Antigravity CLI, [below](#the-same-line-in-the-antigravity-cli-agy)):

```
61 · Opus 5.5 · ctx 34% (346k/1M) · 5h 72% 1h29m · 7d 41%
```

The session's short code comes first: the suffix of the name Claude Code gives the session (`kickstart-one-61` → `61`), the same name other sessions use to message it, so you can tell one agent which other session to talk to. It is read from Claude Code's session registry (`~/.claude/sessions/*.json`, or under `CLAUDE_CONFIG_DIR`); a session you renamed, or that Claude Code has given a title, shows its whole name, and nothing is shown if the registry has no entry. The current model follows (from `model.display_name`) with its thinking effort in brackets when Claude Code reports one, and `fast` while fast mode is on (`Opus 5.5(high - fast)`, from `effort.level` and `fast_mode`), then the context window fill (tokens in context over the full model window, so `ctx 16% (164k/1M)` stays consistent even with auto-compact on, where Claude Code's own `used_percentage` is measured against the compact threshold) and the 5-hour / 7-day plan usage, coloured green under 30%, yellow to 60% and red above. It reads only the statusLine payload Claude Code already passes and that local registry (one `jq` call, about 14ms, no network). While the session is over the limits that give it a ⚠ in Tachi Bar, a red `⚠ 4.1 GB · 134%` appears after the short code; this needs Tachi Bar running, and any other chained status line can show it too from the `TACHI_LOAD_WARNING` environment variable. `cargo install` does not put this script on your machine, so it takes three steps on top of the install above.

1. **Get the script and `jq`.**

   macOS:

   ```sh
   brew install jq
   mkdir -p ~/.claude/statusline
   curl -fsSL https://raw.githubusercontent.com/AhChao/tachi-noti/master/contrib/statusline/context-usage.sh -o ~/.claude/statusline/context-usage.sh
   ```

   Windows (PowerShell):

   ```powershell
   winget install -e --id jqlang.jq
   New-Item -ItemType Directory -Force "$HOME\.claude\statusline" | Out-Null
   Invoke-WebRequest https://raw.githubusercontent.com/AhChao/tachi-noti/master/contrib/statusline/context-usage.sh -OutFile "$HOME\.claude\statusline\context-usage.sh"
   ```

   Working from a clone instead, you can symlink `~/.claude/statusline/context-usage.sh` to the file in the clone, so it follows `git pull`.

2. **Chain it after the capture stage.** In `~/.claude/settings.json` (Windows: `%USERPROFILE%\.claude\settings.json`), `tachi-noti install` has set `statusLine.command` to `<path>/tachi-noti statusline`. Append the chain to it, keeping the path `install` wrote:

   ```json
   "statusLine": {
     "type": "command",
     "command": "/Users/you/.cargo/bin/tachi-noti statusline --chain 'bash ~/.claude/statusline/context-usage.sh'"
   }
   ```

   On Windows the path reads `C:/Users/you/.cargo/bin/tachi-noti.exe`; the chained part is the same, because Claude Code runs it through Git Bash on both platforms. If the command already has a `--chain '...'` (your own status line, kept by `install`), it renders instead of this one: replace that part to switch.

3. **Restart Claude Code.** On Windows open it from a new terminal, so the `jq` that winget just put on the PATH is visible to it.

If the line shows only `ctx --`, `jq` is missing from the PATH Claude Code sees, or the session has not reported usage yet (right after starting).

### The same line in the Antigravity CLI (agy)

agy passes its custom status line the same JSON shape Claude Code does, so the same script renders there too:

```
37c1860b · Gemini 4 Hydrogen (High) · ctx 7% (80k/1M) · 7d 34%
```

The short code is the first 8 characters of the conversation ID (what `/resume` accepts), and the usage part shows one entry per agy quota bucket (`gemini-weekly` reads as `7d`), with the time to reset once it passes 60%. In `~/.gemini/antigravity-cli/settings.json`, call the script directly, without the `tachi-noti statusline` stage (that stage records Claude Code's plan usage for Tachi Bar):

```json
"statusLine": {
  "type": "command",
  "command": "bash ~/.claude/statusline/context-usage.sh",
  "enabled": true
}
```

Add `"stack_with_default": true` to keep agy's own status line above it. agy picks the change up on its next start.

## Updating

Run the same `cargo install` line again; cargo rebuilds when the repository has new commits. `tachi-noti install` does not need to run again unless you moved the programs. Restart Claude Code sessions to pick up hook changes.

macOS (drop `--features bar` if you don't use Tachi Bar):

```sh
cargo install --git https://github.com/AhChao/tachi-noti --locked --features bar
```

Then pick **Restart Tachi Bar** in the menu bar item so the bar runs the new binary.

Windows (PowerShell): stop the tray first, because Windows does not let a running `tachi-bar.exe` be replaced.

```powershell
Stop-Process -Name tachi-bar -ErrorAction SilentlyContinue
cargo install --git https://github.com/AhChao/tachi-noti --locked --features bar
Start-Process tachi-bar
```

Installed from a clone: run `git pull`, then use `cargo install --path . --locked --features bar` in place of the `--git` line; the other steps are the same.

The optional status line script is not part of the binary. Downloaded copies update by running the download command in step 1 [above](#model-and-usage-line-in-claude-code) again; a symlink into a clone updates with `git pull`. Sessions already open pick up the new script and program the next time the line refreshes, no restart needed.

The high memory / CPU warning in the status line needs all three parts up to date: the programs, a restarted Tachi Bar, and the script. With an older script the line works as before, just without the warning.

## Configuration

Optional, at `~/.config/tachi-noti/config.toml` (Windows: `%USERPROFILE%\.config\tachi-noti\config.toml`). Defaults shown are the macOS ones; on Windows the sound names are the `.wav` names from `%WINDIR%\Media` described [above](#windows), and the tray's sound pickers write them for you.

```toml
focus_suppression = true   # skip notification when the session's app is frontmost
min_duration_secs = 0      # skip Stop notifications for turns shorter than this
max_body_len = 120         # truncate notification body to this many chars
# backend = "osascript"    # force a backend instead of auto-detect
# icon = "/path/to.png"    # notification image; unset = Tachi's portrait, "" = none

[sounds]
stop = "Glass"             # completion sound: "TachiBark" = Tachi's woof,
                           # "" = silent, or any sound name from ~/Library/Sounds
                           # or /System/Library/Sounds (extension dropped).
attention = "Basso"        # permission / question / plan-approval sound.
                           # Both settable from the tachi-bar menu (with preview).
```

## Commands

| Command | What it does |
|---|---|
| `tachi-noti hook` | Reads a hook event JSON from stdin and notifies. Used by the hooks; always exits 0 so it can never block Claude Code. |
| `tachi-noti install [--scope user\|project]` | Safely merges hook entries into settings.json: timestamped backup, append-only (existing hooks untouched), idempotent, atomic write. Aborts rather than touch a file it can't parse. |
| `tachi-noti uninstall [--scope ...]` | Removes only tachi-noti's hook entries. |
| `tachi-noti register` / `unregister` | Windows: create / remove the per-user toast identity, Start menu entry and URL protocol (`install` registers automatically). No-op on macOS. |
| `tachi-noti log [-n N]` | Shows the last N notifications (default 20) with relative timestamps. |
| `tachi-noti test` | Sends a sample notification and prints the active backend. |
| `tachi-noti doctor` | Prints backend, bundle-id detection, config, install status per scope, live sessions, history stats. |
| `tachi-bar` | Runs the menu bar session monitor (`--features bar` build). |
| `tachi-bar install-agent` / `uninstall-agent` | Adds/removes a launchd agent (macOS) or HKCU Run entry (Windows) so the bar starts at login. |

## How it works

The installed hooks are:

- `SessionStart` / `SessionEnd` — create and remove the session's state file (also prunes files older than 48 h).
- `UserPromptSubmit` — marks the session running and stamps the task start time; no notification.
- `Stop` — marks it idle, reads the last assistant message from the transcript JSONL (tail-reads the last 256 KB, skips tool-use-only and subagent lines), computes elapsed time, notifies, logs to history. **Background-aware:** when the Stop payload's `background_tasks` still lists a running task (a background subagent or background bash the main turn launched and didn't wait for), this is the main turn yielding, not the work finishing — the notification is suppressed and nothing is logged, so the real final Stop (once `background_tasks` has drained) rings exactly once instead of firing a premature "complete" for every yield. Versions of Claude Code that don't emit `background_tasks` fall back to ringing on every Stop, as before.
- `PermissionRequest` — the **primary** permission signal: it fires only when a dialog actually appears, so tools auto-allowed by your allowlist, acceptEdits, or auto mode can never produce a false alert (Claude Code's `Notification` event does fire spuriously in those modes — upstream issue #30233, closed as not-planned). It carries structured tool info: ExitPlanMode → "plan ready", anything else → permission with the exact command/file in the popup.
- `Notification` (matcher `permission_prompt|worker_permission_prompt|elicitation_dialog|elicitation_url_dialog`) — fallback for PermissionRequest and Elicitation, plus agent-team workers asking this session for a permission. A 10-second dedup window guarantees one popup per dialog regardless of which event lands first, and its generic message never overwrites the structured detail. Skipped under `bypassPermissions`. `idle_prompt` is not subscribed: a finished turn is free capacity, not a wait.
- `PreToolUse` (every tool) — for `AskUserQuestion`: Claude Code fires **no Notification** for multiple-choice questions (the session waits silently); this hook both marks the wait and sends the otherwise-missing popup with the question text. For any other tool on an idle session: marks it running before the tool starts, so a turn begun without `UserPromptSubmit` turns green even when its first tool is a long build. On a session that is already running or waiting it returns after one state-file read (about 10 ms), since the hook blocks the tool until it exits. Installs from before this change scoped the matcher to `AskUserQuestion`; re-running `tachi-noti install` widens it, and `doctor` flags the old matcher.
- `PostToolUse`, `PostToolUseFailure`, `PermissionDenied` — a tool call is over, whether it succeeded, failed or was denied, so its permission dialog has been answered and the session flips back to running. A permission wait records which agent is blocked (the main conversation, or a subagent by `agent_id`), and only that agent's tool results clear it: a parallel subagent finishing a `Read` no longer turns a blocked session green. Plan/question waits are only cleared by their own tool completing, and MCP input waits only by `ElicitationResult`. A failure caused by an interrupt is left to `Interrupt`. On an idle session it marks the session running and starts the task clock: a turn can begin without `UserPromptSubmit` (`!` bash output fed to the model, a background task's completion notice, `/loop` or cron wakeups), and tool activity is the first sign of it. Otherwise just a ≤1-per-minute liveness heartbeat.

- `Interrupt` (Claude Code 2.1.335+) — Esc, or a permission dialog answered "No", ends the turn without a `Stop`; this marks the session idle. No popup: whoever pressed Esc already knows. Before it existed an interrupted session stayed green for up to 30 minutes.
- `StopFailure` — the turn died on an API error (usage limit, server error, response too long). It fires instead of `Stop`: marks the session idle and sends an attention popup such as "Stopped: usage limit reached".
- `Elicitation` / `ElicitationResult` — an MCP server needs the user to fill in a form or open a URL. Marks the session waiting ("input?") at once, with the server and its message in the popup; the answer flips it back to running.

A session whose last `Stop` reported background work still running stays green in the bar even when it is silent for more than 30 minutes (a long background build), as long as its Claude process is alive; the stale-running demotion still applies to sessions without a recorded pid.

Upgrading: run `tachi-noti install` again — it appends only the missing hook events and corrects the matchers of groups that hold only tachi-noti's hook (`doctor` will remind you).

Implementation notes:

- Everything OS-specific lives behind `src/platform/` (`macos/`, `windows/`), whose `mod.rs` documents the contract both implement: process introspection and load counters, host-app detection and focus, notification delivery, sounds, shell invocation and app registration. Nothing outside it uses `cfg(target_os)`. The tray/menu bar content is built once in `bar::menu` and rendered natively by `macos_ui` (AppKit) and `windows_tray` (tray-icon). CI builds and tests both OSes.

- The session's host app is identified by the `__CFBundleIdentifier` env var (falls back to a `TERM_PROGRAM` map), used both for click-to-focus and for frontmost comparison via `lsappinfo`.
- Notification text is passed strictly via argv (AppleScript `on run argv` / discrete `Command` args) — message content can never be injected into a shell or script.
- Git branch is read directly from `.git/HEAD` (handles worktrees and detached HEAD) — no `git` subprocess.
- Tachi's portrait is embedded with `include_bytes!` and materialized to `~/Library/Caches/tachi-noti/tachi-head.png` on first use; it's passed as both `-appIcon` and `-contentImage` since recent macOS ignores the former.
- Debugging: `TACHI_NOTI_DEBUG=1` logs hook errors to `~/Library/Caches/tachi-noti/debug.log` (Windows: `%LOCALAPPDATA%\tachi-noti\debug.log`); otherwise the hook path is silent by design.
