# Plan for v1.4: fix it with one click

Goal: v1.3 shows what slows your PC. v1.4 lets you fix it with one click, safely.

## Done when

- [x] **Close button**: next to a program in the top lists. It asks first.
- [x] **Protected programs**: Windows programs and Rust Monitor itself can never be closed from the page.
- [x] **Slow-PC helper**: when there is an alert, the page says who causes it, in plain words, with the Close button.
      Example: "Memory is 91% full. Chrome uses 4 GB. Close it?"
- [x] Version says 1.4.0, docs updated, tests pass, the zip works on a clean folder.

## Rules

- **You press every button.** The monitor never closes anything by itself.
- **Closing is gentle first.** The program gets a chance to ask you to save. "Force close" is a second step.
- **Only your own programs.** Never Windows programs, other users' programs, or Rust Monitor.
- **Nothing is deleted.** No file is touched.
- **Only on your PC**, with your token. Same as the Disk and Startup pages.
- The page never says "safe to close". It says what the program uses and warns that unsaved work may be lost.

## Steps (each one finished and checked before the next)

1. **Close button and protected list.** Ask "Close chrome.exe (37 running)? Unsaved work may be lost." Test with a harmless program we start ourselves, never one of yours.
2. **Slow-PC helper.** Put the cause sentence and the Close button together.
3. **Wrap-up.** Version 1.4.0, docs, release.

## Later (not in v1.4)

- Daily summary (a "Today" tab; history stays at 24 hours)
- Clean-up suggestions (needs the most care: Recycle Bin only, only with your OK)
- Battery and temperature
- Light/dark switch
- One single .exe
- Update check

## Your choices

- Only steps 1 and 2 now.
- History stays at 24 hours.
