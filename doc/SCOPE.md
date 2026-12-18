# Scope: what "finished" means for Rust Monitor v1.0

The goal was to learn Rust by building a small monitoring platform (the 8 steps of the roadmap).
That is **done**. This file stops the project from growing for ever.

## v1.0 is finished when ALL of these are true

- [x] The 8 roadmap steps work: system info, metrics, background collection, terminal dashboard,
      server, security (tokens + TLS), web dashboard (history + alerts), service/release/benchmarks.
- [x] A review found no unfixed bug in the code (review 1: 5 problems, all fixed).
- [x] The last known security gap is closed (wrong-token guessing is limited). **M1**
- [x] No known weakness in the way files and threads are handled. **M2, M3, M4**
- [x] A new reader can understand and run the project from the README. **M5**
- [x] Tests pass on Windows **and** Linux after the last change. **M6**

When the boxes are ticked: tag `v1.0`, and stop adding features.

## v1.1: "for me alone" (the whole list; same rules apply)

Goal: run on ONE personal PC and tell me when something is wrong, without me looking.
Moved up from "Parked" because there is now a real user (the owner) who needs them.

| # | What | Done when |
|---|---|---|
| P1 ✔ | Desktop pop-up when an alert starts (once per problem) | A test pop-up shows; no repeats while the alert lasts |
| P2 ✔ | Start at login, hidden. Commands: install / remove / stop / restart / open | Install, reboot-free check, and remove all work |
| P3 ✔ | History saved to disk, 24 hours, restored on start | Restart keeps the charts; gaps are drawn as gaps |
| P4 ✔ | Alert limits in a settings file | A wrong value gives a clear error; a typo in a name is rejected |

Not part of v1.1: anything for several users or several machines.

## v1.2: "who is slow?", click to run, download (the whole list; details in PLAN-v1.2.md)

| # | What | Done when |
|---|---|---|
| T1 ✔ | Top programs by CPU and by memory, copies of one program added together | Both tables on the page; old agents still work |
| T2 ✔ | An alert names the program to blame | "CPU at 95% (limit 90%): chrome.exe (x14) 42%" |
| T3 ✔ | `rust-monitor-app.exe`: double-click starts the hidden monitor and opens the page | No console window; asks once about start at login |
| T4 ✔ | An icon built into the programs | Shown in Explorer |
| T5 | A zip on GitHub Releases that runs on another Windows PC | Unzipped into an empty folder, double-click works |

Not part of v1.2: see the new rows in "Parked" (disk helper, startup list, battery, daily summary, quick actions, tray icon, signing).

## v1.3: "what is eating my PC?" + tray icon (the whole list; details in PLAN-v1.3.md)

| # | What | Done when |
|---|---|---|
| A1 ✔ | Real app window (own icon, no address bar) showing the dashboard | Double-click opens it; closing it leaves the monitor running |
| A2 ✔ | Only one window; a second start brings it to the front | No duplicates |
| A3 ✔ | If WebView2 is missing, fall back to the browser with a message | Message explains why |
| S1 ✔ | Startup list: what starts at login | Page lists name, command, source, on/off |
| S2 ✔ | Switch a per-user startup entry off/on | Reversible; same flag Task Manager uses |
| D1 ✔ | Drives shown one by one | Each drive used / total on the page |
| D2 ✔ | Disk scan: biggest folders and files (shows only, never deletes) | Button works; time limit; low priority |
| R1 ✔ | Tray icon with tooltip and Open / Quit menu | Icon appears; Quit saves history and stops |
| V1 ✔ | Version number says 1.3.0 | `--version` shows it |

Not part of v1.3: code signing (your decision: skip), single-exe build, battery, daily summary, close-a-program button.

## v1.4: "fix it with one click" (details in PLAN-v1.4.md)

| # | What | Done when |
|---|---|---|
| C1 ✔ | Close button next to a program in the top lists | Asks first; gentle close, then a separate "Force close" |
| C2 ✔ | Protected programs | Windows programs, other users' programs and Rust Monitor are refused |
| H1 ✔ | Slow-PC helper | An alert names the program and offers Close |
| V1 ✔ | Version says 1.4.0 | `--version` shows it |

Not part of v1.4: daily summary, clean-up suggestions, battery, single exe, update check.

## v1.5: "free up space" (details in PLAN-v1.5.md)

| # | What | Done when |
|---|---|---|
| U1 ✔ | Update check | The page says when a newer release exists; asks GitHub at most every 6 hours; can be switched off |
| F1 ✔ | Free up space (Disk page) | Temp files, crash reports, thumbnails, browser and dev caches, Recycle Bin: sizes first, tick, confirm, delete, report |
| F2 ✔ | Big things (Disk page) | Tabs: project folders (`node_modules`, Rust `target`) deleted; big files, old downloads and copies of the same file go to the Recycle Bin (one copy always stays); Docker is shown only |
| F3 ✔ | Long lists | 10 rows, then scroll; select all and search |
| V1 ✔ | Version says 1.5.0 | `--version` shows it |

Not part of v1.5: daily summary (declined), battery, single exe, cleaning Docker itself.

## v1.6: "put my workspace back" (details in PLAN-v1.6.md)

| # | What | Done when |
|---|---|---|
| W1 ✔ | Workspace snapshots | Every 30 s and on lock / sleep / shutdown: your open programs and window places (no titles, no arguments); crash safe; last 10 sessions kept |
| W2 ✔ | Workspace tab | Last sessions, fullest first, tick boxes, "already open" marker, select all and search |
| W3 ✔ | Restore | Starts the ticked programs and puts their windows back; refuses Windows programs, temp and Downloads programs; report per program |
| W4 ✔ | Start at login keeps up to date | A newer app replaces the copy that starts at login; an older app never does |
| V1 ✔ | Version says 1.6.0 | `--version` shows it |

Not part of v1.6 (planned for v1.7): Explorer folders and VS Code projects, named workspaces, automatic restore after
login, a "never save these apps" list. Later: browser tabs (needs an extension), terminals, Docker containers.

## Must do now (the whole list)

| # | What | Why |
|---|---|---|
| M1 | Limit failed logins per address (10 wrong tokens in 60 s = blocked for 60 s) | The one open security gap |
| M2 | Collector runs on its own thread, not on the async workers | It blocks ~17 ms per sample |
| M3 | Secret files keep mode 0600 even if the file already existed (Unix) | Credentials could stay readable |
| M4 | Make the "machine goes offline" test immune to slow computers | It used fixed 300/500 ms timers |
| M5 | `README.md`: what it is, how it fits together, how to run, how it is secured | Needed to hand the project to anyone |
| M6 | Run all tests again on Linux (Docker) | The last change was only tested on Windows |

## Parked on purpose (NOT in v1.0)

Each item needs a real need first. Do not start one "just because".

| Idea | Why it is parked |
|---|---|
| ~~Save history to disk~~ | Done in v1.1 |
| ~~Disk space helper~~ | Planned in v1.3 (D1, D2) |
| ~~List of programs that start at login~~ | Planned in v1.3 (S1, S2) |
| "Never save these apps" list for workspace memory | First thing for v1.7 |
| Battery and temperature | Only useful on a laptop; hardware support varies |
| Daily summary note | You said no (v1.4 talks) |
| ~~Quick action: close a stuck program~~ | Done in v1.4 (asks first, gentle first, own programs only) |
| ~~Tray icon~~ | Planned in v1.3 (R1) |
| Fully native Rust screens (no web page, e.g. egui) | Large rewrite; the app window (A1) gives the app feel for much less |
| One single .exe instead of two | Two files work; needs a design for "no console" and "terminal commands" in one program |
| Code signing of the .exe | Costs money; Windows shows "unknown publisher" until then |
| Remove stale OFFLINE machines from the page | Needs an admin login in the web page; today: `curl -X DELETE` (see deploy/README.md) |
| ~~Alert thresholds in settings~~ | Done in v1.1 |
| Email / Slack notifications | A server that sends requests needs its own security work |
| Several users / roles / single sign-on | Big feature; one viewer token is enough for a small team |
| Dockerfile and CI on GitHub | Needs your decision to start builds on GitHub |
| macOS support and builds | Nobody here needs it; the code should mostly work |
| Testing the Windows service and systemd units on a real machine | Needs an administrator and a spare machine |
| Tests for the terminal dashboard's key handling | Low risk; the drawing is already tested |
| A licence | Your decision (the repo is private) |
| MSRV (`rust-version`) | Tested only with Rust 1.100; set it after testing older versions |

## Rules to stay finished

1. A new idea goes into the "Parked" table, with one line on why. It does not go into the code.
2. A parked item moves to "Must do" only when (a) a real user needs it, or (b) it is a bug or a
   security problem.
3. A bug fix always comes with a test.
