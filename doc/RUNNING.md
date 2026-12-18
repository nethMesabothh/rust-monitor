# How to run Rust Monitor

You need Rust (`cargo`). Nothing else.

## The easiest way (Windows): double-click

Download the zip from the project's GitHub Releases page and unzip it into a folder.
Keep both files together, then double-click **Rust Monitor.exe** (it needs `rust-monitor-server.exe` next to it).

- The first time it asks "Start Rust Monitor automatically when you log in?" (you are asked once).
- Your browser opens the dashboard, already logged in. Double-click again any time to open it again.
- Windows may show "Windows protected your PC" because the file is not signed: click **More info**, then **Run anyway**.
- Building from source instead? `cargo build --release`, then double-click `target\release\rust-monitor-app.exe`.
- To stop it: `rust-monitor-server.exe --stop` in a terminal. To stop it starting at login:
  `rust-monitor-server.exe --remove-autostart`.

## The easy way for developers: one command

```
cargo run --release --bin rust-monitor-server -- --local
```

Your browser opens with the dashboard, already logged in, showing **this PC**.
Press `Ctrl+C` in the terminal to stop. (Plain HTTP, this PC only: that is why it needs no certificate.)

If the port is busy: `RUST_MONITOR_BIND=127.0.0.1:8081` before the command (Git Bash: `export ...`).

## For your own PC: always on, hidden, with pop-ups

```
rust-monitor-server --install-autostart     # copies itself, starts hidden at every login, starts now
rust-monitor-server --open                  # open the dashboard (same link every time)
```

(Use `target\release\rust-monitor-server.exe` for the first command. Afterwards a copy lives in
`%APPDATA%\rust-monitor\local\bin`, so rebuilding the project never gets blocked.)

What it does for you:
- **An icon near the clock** (Windows). Hover: CPU, memory and alerts. Left click opens the app window.
  Right click: **Open** or **Quit** (Quit saves your history first, then stops the monitor; it starts again at the
  next login if you chose start at login). If you do not see it, it may be in the hidden-icons arrow next to the clock.
- **App window** with three tabs: **Machines** (charts, top programs, drives), **Disk** (what fills it: biggest folders
  and files, read only; plus **Free up space** and **Big things**, which delete only after you tick and confirm) and **Startup** (what starts at login; switch your own entries off and on again). In the top programs lists, **Close** asks the program to close (it may offer to save); **Force close** is a second press. Windows programs and Rust Monitor itself are never closed.
- **Pop-up** when an alert starts (for example "Disk at 91%"). One per problem, not every few seconds.
- **Workspace memory (v1.6, in progress)**: a **Workspace** tab shows your last sessions, and **Restore** opens the programs you tick and puts their windows back. It saves every 30 seconds, and when the PC locks, sleeps or shuts down, it saves which of your programs are open and where their windows are (file path and window layout only, no titles, no addresses, no arguments). Switch off with `"workspace_snapshots": false` in settings.json.
- **Starts with your PC**: if you said Yes to "start when you log in", the hidden monitor (and its tray icon) starts at every login. When you open a newer **Rust Monitor.exe**, it also updates the copy that starts at login (an older app never puts an older copy back), so a restart never brings back an old version. Change it any time in the **Startup** tab (the entry is called RustMonitor) or with `rust-monitor-server --remove-autostart`.
- **24 hours of history**, saved to disk every minute and restored after a restart or reboot.
- **Your own alert limits**: `rust-monitor-server --settings` creates and shows `settings.json`.
  Edit it, then `rust-monitor-server --restart`. A typo in a name is reported as an error.

| Command | Does |
|---|---|
| `--local --background` | start a hidden copy now |
| `--stop` / `--restart` | stop / restart the hidden copy |
| `--remove-autostart` | stop it and do not start at login any more |
| `--notify-test` | show a test pop-up |
| `--version` | show the version |

Files are in `%APPDATA%\rust-monitor\local\` (settings, history, log, saved token).

## Only the terminal dashboard

```
cargo run --release
```
Press `q` to quit.

## Many machines (secure mode)

See `deploy/README.md`. Short version: start `rust-monitor-server` (HTTPS), then run the agent on each
machine with `RUST_MONITOR_SERVER`, `RUST_MONITOR_CA_CERT` and, the first time, `RUST_MONITOR_ENROLL_KEY`.

## Changing the web page (optional, needs Node)

The page is React, in `web/`. The built result is kept in `src/web/`, so normal users never need Node.

```
cd web
npm install --ignore-scripts
npm run dev      # live editing; start the server with --local in another terminal
npm test         # page tests
npm run build    # writes the finished page into src/web/ (then rebuild the Rust server)
```

## Checks

```
cargo test
cargo clippy --all-targets
```
