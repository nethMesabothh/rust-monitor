# Plan for v1.2: "Who is slow?" + click to run + download

Goal: find out which program makes the PC slow, run the monitor by double-clicking an icon, and download it on another laptop.

## Finish line (when v1.2 is done)

- [ ] **Top programs** shows the top 5 programs by CPU and by memory, live on the dashboard.
- [ ] **Alert pop-up names the cause**, e.g. "CPU at 95% (limit 90%): chrome.exe 40%".
- [ ] **`Rust Monitor.exe`**: double-click starts the monitor (if it is not running) and opens the dashboard. No terminal window.
- [ ] **First run asks once**: "Start Rust Monitor when you log in?"
- [ ] **An icon** is built into the exe.
- [ ] **GitHub Release** with one zip, tested from a fresh folder.
- [ ] Docs updated (README, RUNNING, SCOPE). All tests and clippy pass on Windows and Linux.

## Part 1: Top programs

- The collector reads the running programs every few seconds and keeps the top 5 by CPU and the top 5 by memory.
- **Privacy:** only the program name, CPU % and memory are stored. Never the command line (it can contain passwords).
- The report gets a new optional field, so old agents still work.
- The dashboard gets a "Top programs" box.
- When an alert starts, the pop-up and the alert list name the main cause.
- Tests: sorting, limits (5 items, name length), old reports without the field, alert text.

## Part 2: Click the icon to run

- New program `Rust Monitor.exe` (no console window).
- Double-click: start the background monitor if it is not running, wait until it is up, open the dashboard.
- First run: ask once about starting at login, and remember the answer.
- Draw a simple icon and build it into the exe.
- Not included: a tray icon (parked).

## Part 3: Download on another laptop

- Build the exe on this PC and zip it. The web page is already inside the exe, so the laptop does not need Rust.
- Publish it as a GitHub Release with the `gh` tool. No GitHub Actions workflow.
- The exe is not code-signed, so Windows SmartScreen shows "unknown publisher". Click "More info", then "Run anyway".
- The repo is private, so you must be logged in to GitHub to download.
- Test the zip in a fresh folder before publishing.

## Parked (not in v1.2)

- Disk space helper (what fills the drives; shows only, never deletes)
- Startup programs list
- Battery and temperature
- Daily summary
- Quick actions (close a stuck program)
- Tray icon
- Code signing

## Order of work

1. Top programs, then tests.
2. Click-to-run app and icon.
3. Docs and SCOPE.md.
4. Build the zip and test it in a fresh folder.
5. Stop and ask before any push or release.

## Rules

- No push, no release and no commit without your OK.
- No new feature starts until the finish line above is done; new ideas go to Parked.
