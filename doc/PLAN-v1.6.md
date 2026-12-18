# Plan for v1.6: Workspace recovery ("Rewind")

Goal: after a restart, a crash or a power cut, you see what was open and bring it back with one click.
This is about putting your **workspace** back (apps and where their windows were). It does not restore the
computer's memory, unsaved documents or running network connections.

## Done when (first slice)

- [ ] The monitor saves a **snapshot** of your open apps and their windows every 30 seconds, and also when you lock the
      PC, it goes to sleep, or Windows shuts down.
- [ ] A power cut or crash keeps the **last good snapshot** (never a half-written file).
- [ ] A **Workspace** tab shows the last session ("Welcome back"): the apps, with tick boxes.
- [ ] **Restore** starts the ticked apps and puts each window back (position, size, maximized or not, which monitor).
- [ ] Apps that are already running are not started twice. Windows programs and Rust Monitor are never restored.
- [ ] Version says 1.6.0, docs updated, tests pass on Windows and Linux, the zip works on a clean folder.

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

1. **Snapshot engine (no screen yet).** Finds your open windows, the program behind each, and the window layout.
   Saves it safely every 30 seconds and on lock / sleep / shutdown. Keeps the last good one and the last 10 sessions.
   Tests use programs we start ourselves (never yours).
2. **Workspace tab.** "Welcome back": last session with date, number of apps and monitors, tick boxes, and an
   "already open" marker. Read only.
3. **Restore.** Starts the ticked apps and puts windows back. Handles a missing program, a missing monitor
   (the window goes to the main screen) and "already running". Tested with a harmless program we start ourselves.
4. **Explorer folders and VS Code projects.**
5. **Named workspaces and history** (save now, restore later, choose from the last sessions).
6. **Recovery modes:** Manual (default), Smart (safe apps automatically, ask for the rest), Automatic.
7. **Wrap-up:** version 1.6.0, docs, release.

## Open questions for you

1. Should step 1-3 be the whole v1.6, with steps 4-6 as v1.7? (Recommended: yes, smaller releases.)
2. Any apps you never want saved (for example a banking app or a password manager)? A "never save these" list is
   easy and I would add it in step 2.

## Not a goal

Screenshots, AI summaries, activity timelines, restoring process memory, restoring unsaved files.
