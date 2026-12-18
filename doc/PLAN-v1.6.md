# Plan for v1.6: Workspace recovery ("Rewind")

**v1.6 = steps 1 to 3 only** (decided). Steps 4 to 6 are v1.7.

Goal: after a restart, a crash or a power cut, you see what was open and bring it back with one click.
This is about putting your **workspace** back (apps and where their windows were). It does not restore the
computer's memory, unsaved documents or running network connections.

## Done when (first slice)

- [x] The monitor saves a **snapshot** of your open apps and their windows every 30 seconds, and also when you lock the
      PC, it goes to sleep, or Windows shuts down.
- [x] A power cut or crash keeps the **last good snapshot** (never a half-written file).
- [x] A **Workspace** tab shows the last session ("Welcome back"): the apps, with tick boxes.
- [x] **Restore** starts the ticked apps and puts each window back (position, size, maximized or not, which monitor).
- [x] Apps that are already running are not started twice. Windows programs and Rust Monitor are never restored.
- [x] Version says 1.6.0, docs updated, tests pass on Windows and Linux, the zip works on a clean folder.

## What it can and cannot bring back

| Thing | In this plan? | How |
|---|---|---|
| Open apps (your own, not Windows) | **Yes, first slice** | Path of the program (.exe) |
| Window position, size, maximized, monitor | **Yes, first slice** | Windows window calls |
| File Explorer folders | Step 4 (small) | Windows Shell |
| VS Code projects | Step 4 (small) | Project folder from the saved snapshot |
| Named workspaces ("Development", "Gaming") | Step 5 | Same snapshot, saved under a name |
| Automatic restore after login | Step 6, off by default | Setting |
| Chrome / Edge tabs | **Later, separate plan** | Needs a browser extension. Chrome and Edge also have "continue where you left off". |
| Terminal folders, Docker containers | **Later** | Starting services is risky: it would always ask first |
| Unsaved documents, scroll position | **No** | Only the app itself can do this |
| Memory, network connections | **No** | Not possible after a shutdown |

## Rules

- **You press Restore.** Nothing is started on its own in the first slice. (Automatic restore is a later step, off by default.)
- **Private by default.** We save only the program path and the window layout. We do **not** save command-line
  arguments, web addresses or window titles, because they can hold passwords or tokens. The file stays on your PC in
  your own folder (`%APPDATA%\rust-monitor\local`), never sent anywhere.
- **Only your own programs.** Same protected list as the Close button: no Windows programs, no other users'
  programs, no Rust Monitor.
- **Safe starting.** Before starting a program the monitor checks that the file still exists and is not in a
  temp or download folder. It shows the path in the list so you can see what will start.
- **Crash safe.** Every save writes a new file next to the old one, then swaps it in. A power cut leaves the old
  good file. Corrupt files are ignored, never crash the monitor.
- **No duplicates.** If an app with the same path is already running, it is skipped (shown as "already open").
- **Light on the PC.** A snapshot takes a few milliseconds, at low priority. Nothing is saved when nothing changed.

## Steps (each one finished and checked before the next)

1. **Snapshot engine (no screen yet). BUILT.** Finds your open windows, the program behind each, and the window layout.
   Saves it safely every 30 seconds and on lock / sleep / shutdown. Keeps the last good one and the last 10 sessions.
   Tests use programs we start ourselves (never yours).
2. **Workspace tab. BUILT.** "Welcome back": last session with date, number of apps and monitors, tick boxes, and an
   "already open" marker. Read only.
3. **Restore. BUILT.** Starts the ticked apps and puts windows back. Handles a missing program, a missing monitor
   (the window goes to the main screen) and "already running". Tested with a harmless program we start ourselves.
4. **Explorer folders and VS Code projects.**
5. **Named workspaces and history** (save now, restore later, choose from the last sessions).
6. **Recovery modes:** Manual (default), Smart (safe apps automatically, ask for the rest), Automatic.
7. **Wrap-up: DONE.** Version 1.6.0, docs, release zip.

## How step 1 works (built)

- Code: `src/workspace.rs`. Files: `%APPDATA%\rust-monitor\local\workspace\current.json` (this session) and
  `history\session-<time>.json` (the last 10 finished sessions).
- Every 30 seconds it looks at your windows, and saves only if the picture changed. It also saves when the PC locks,
  goes to sleep, or Windows asks programs to close for a shutdown (it never blocks a shutdown).
- At every start of the monitor, the last picture moves into the history first, so a new (empty) desktop never
  overwrites it. An empty picture is never saved over a real one.
- Switch it off with `"workspace_snapshots": false` in settings.json.
- **Step 2 note:** a session that started with an empty desktop can also end up in the history. The Workspace tab
  therefore lists the last sessions with their number of apps, and by default shows the richest recent one.
- Tested: windows we open ourselves, power-cut leftovers, damaged files, lock/sleep/shutdown messages sent to our own
  hidden window, and a real run on this PC. **Not tried:** a real shutdown or sleep of the PC.

## How steps 2 and 3 work (built)

- **Workspace tab:** lists the last sessions (fullest first), counts, tick boxes (programs already open are not ticked),
  select all and search.
- **Restore:** you tick, press Restore, confirm. The page sends the session id and the numbers of the ticked lines.
  The monitor reads the paths from its own saved file, never from the page.
- Starts a program only if the file exists, is an `.exe`, is not a Windows or Rust Monitor program and not in a temp or
  Downloads folder. No arguments. Already-running programs are skipped.
- Then it waits (up to 25 s, and 3 s after the first window shows up) for the windows and puts each one back:
  position, size, maximized or minimized. A missing screen: the window goes to the first screen, cut down to fit.
  Windows may refuse to move a program that runs as administrator: that is counted as "not placed".
- The report lists every program: opened (with windows placed), already open, file not found, not allowed, could not start.
- Tested with a pretend PC (every rule), a real window we place ourselves, and a real run with a tiny test program:
  it started, its window landed at the saved place and size, a Windows program was refused, a missing file was reported.
- **Not tried:** a real reboot, a second screen going missing, and programs that open their window slowly or through a
  launcher (some start another program and exit, so their windows may not be found; they are then reported as
  "opened" with 0 windows placed).

## Decisions

1. v1.6 is steps 1 to 3 only. Steps 4 to 6 (Explorer folders and VS Code projects, named workspaces, recovery
   modes such as automatic restore after login) are v1.7. Decided.
2. A "never save these apps" list is not built yet. It is the first thing to add in v1.7.
3. Start at login: a newer app now updates the copy that starts at login (added during v1.6, see PLAN-v1.5 / RUNNING).

## Not a goal

Screenshots, AI summaries, activity timelines, restoring process memory, restoring unsaved files.
