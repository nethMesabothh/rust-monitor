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
| Save history to disk (survives server restart) | Agents refill the charts within minutes; adds a storage format to maintain |
| Remove stale OFFLINE machines from the page | Needs an admin login in the web page; today: `curl -X DELETE` (see deploy/README.md) |
| Alert thresholds in settings (not in code) | Defaults (90% / 60 s) are sensible; easy to add when someone asks |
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
