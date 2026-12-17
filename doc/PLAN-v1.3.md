# Plan for v1.3: a real app window + "What is eating my PC?" + tray icon

Goal: make it a real application window (not a browser tab), answer the two questions the monitor raises but cannot answer yet ("the disk is 91%: what fills it?",
"why is boot slow?"), and make it feel like a real app with an icon near the clock.

Not in v1.3: code signing (costs money, your decision), single-exe build, battery/temperature, daily summary,
"close a stuck program" button. They stay on the Parked list in SCOPE.md.

## Finish line (v1.3 is done when ALL of these are true)

- [x] **A1 App window**: double-clicking `Rust Monitor.exe` opens a real window (own icon, own taskbar button,
      no address bar, no tabs) that shows the dashboard. Closing the window leaves the hidden monitor running.
- [x] **A2 One window only**: double-clicking again brings the existing window to the front.
- [x] **A3 Fallback**: if Windows' WebView2 is missing, the page opens in the normal browser and a message says why.
- [x] **S1 Startup list**: the page lists what starts at login (name, command, where it comes from, on/off).
- [x] **S2 Startup on/off**: you can switch a per-user entry off and on again from the page. Reversible.
- [x] **D1 Drives**: the page shows each drive (used / total), not only one summed number.
- [x] **D2 Disk scan**: a "Scan" button lists the biggest folders and the biggest files in your user folder
      (or the whole system drive, slower). Shows only. Nothing is ever deleted.
- [ ] **R1 Tray icon**: an icon near the clock with a tooltip (CPU, memory, alerts) and a menu:
      Open dashboard (opens the app window) / Quit.
- [ ] **V1** `--version` and the Cargo version say 1.3.0 (today it says 0.1.0).
- [ ] Docs updated; all tests and clippy pass on Windows and Linux; a zip tested in an empty folder.

## Rules for this version

- **Nothing deletes or changes your files.** The disk scan reads sizes only. The startup switch only flips
  Windows' own "enabled/disabled" flag (the one Task Manager uses); it never edits or removes the entry itself.
- **Local mode only.** These pages show file and program names, so the server offers them only in personal
  mode (`--local`, 127.0.0.1) and only with the viewer token. In multi-machine mode they answer 404.
- **Not slow.** The scan runs on one low-priority thread, only when you press the button, one at a time,
  with a time limit (120 s) and a size limit, and it never follows shortcuts/junctions (no endless loops).
- Windows first. The startup list and the tray icon are Windows-only; the disk scan also builds on Linux.

## Part 1: App window (A1, A2, A3)

- Same React page, shown in a native window through Windows' built-in WebView2 (crates `wry` + `tao`; no
  browser engine is shipped in the zip). Nothing in the page has to be rewritten.
- `Rust Monitor.exe` still starts the hidden server first, then opens the window on `http://127.0.0.1:<port>/#token=...`
  (the token stays in the part of the link that is never sent to the server).
- Closing the window exits only the app. The server keeps running (and the tray icon, later).
- One window: a second start finds the first window (by a named lock) and brings it to the front.
- Safety: the window may only show our own address (127.0.0.1 and our port); any other link is refused or
  opened in the normal browser; no developer tools in release builds; no pop-up windows.
- Fallback: if the window cannot be created (WebView2 missing), open the normal browser as in v1.2 and say why.
- Tests: pure functions (allowed-address check, window-title/lock name); real run: window exists, shows the
  live page (I take a screenshot of it and look), second start does not open a second window, closing it leaves
  the server running; no leftover processes.
- Cost: the window uses about 100 MB or more of memory while it is open (the always-on server stays tiny).
  `Rust Monitor.exe` grows from 0.3 MB to a few MB.

## Part 2: Startup list (S1, S2)

- Sources: registry `Run` keys (current user, and machine-wide) and the two Startup folders.
  Not covered (said on the page): scheduled tasks and services.
- "On/off" is read from Windows' `StartupApproved` flags, so it matches Task Manager.
- Switch: only entries of the current user (HKCU Run, your Startup folder). Machine-wide entries need an
  administrator: the page says "change it in Task Manager".
- The switch only accepts an id that the list just returned (no free-text paths from the browser).
- Rust Monitor's own entry is marked "this is Rust Monitor".
- API (viewer token, local mode): `GET /api/v1/local/startup`, `POST /api/v1/local/startup/toggle`.
- Tests: parsing and flags with a fake source; toggle only for known ids; 404 outside local mode;
  real run on this PC; restore the original state after the test.

## Part 3: Disk helper (D1, D2)

- D1: the report gets an optional list of drives (name, used, total). Old agents still work.
- D2: a scan walks one root (your user folder, or the system drive) and reports the top 15 folders (down to
  3 levels) and the top 15 files, with sizes, plus how long it took and whether it stopped early.
- Safety/speed: low priority, 120 s limit, one scan at a time, junctions/symlinks skipped, no file contents read.
- API (viewer token, local mode): `GET /api/v1/local/disk` (last result), `POST /api/v1/local/disk/scan`.
- The page shows the result with a bar per folder. No "delete" button, no "open folder" button.
- Tests: size adding and ordering on a temp folder tree, limits (time, count), symlink loop safety,
  one-at-a-time, 404 outside local mode; real run on this PC with timing.

## Part 4: Tray icon (R1)

- Lives in the hidden server (personal mode, Windows): a small window-less message loop on its own thread.
- Tooltip: "Rust Monitor: CPU 12%, memory 55%, 1 alert". Menu: Open dashboard, Quit.
- Quit stops the server the same safe way as `--stop` (history saved first). It starts again at the next
  login if you chose start-at-login.
- If Explorer restarts, the icon comes back. No tray on Linux (the server just runs without it).
- Tests: tooltip text and menu actions as plain functions; real run: icon is created and the menu
  message makes the server stop and save. You confirm with your own eyes that the icon is visible.

## Part 5: Version, docs, release

- V1: set the version to 1.3.0. Update README, RUNNING, SCOPE; tick the boxes above.
- Build, zip, test in an empty folder, then STOP and ask you before any push or release.

## Order of work

1. Part 1 (app window), then check with you.
2. Part 2 (startup list), then check with you.
3. Part 3 (disk helper), then check with you.
4. Part 4 (tray icon), then check with you.
5. Part 5, zip, tests (Windows + Linux).
6. Ask before commit, push and release (same as v1.2).

## Risks, said honestly

- I cannot see your screen: for the tray icon and the pages I check by tests and by calling the real
  program, and you confirm how it looks.
- The startup list does not see everything Task Manager sees (scheduled tasks, some store apps).
- A full-drive scan can be slow on a big disk; it stops at the time limit and says so.
- New dependencies: `wry` and `tao` (the window), `winreg` (registry) and more `windows-sys` features (tray, priority).
- The window needs WebView2 (built into Windows 11, on most Windows 10 PCs). Without it you get the browser fallback.
- A fully native Rust screen (no web page at all) was considered and parked: much more work for a small gain.
