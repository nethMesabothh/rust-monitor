# How to run Rust Monitor

You need Rust (`cargo`). Nothing else.

## The easy way: one command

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
- **Pop-up** when an alert starts (for example "Disk at 91%"). One per problem, not every few seconds.
- **24 hours of history**, saved to disk every minute and restored after a restart or reboot.
- **Your own alert limits**: `rust-monitor-server --settings` creates and shows `settings.json`.
  Edit it, then `rust-monitor-server --restart`. A typo in a name is reported as an error.

| Command | Does |
|---|---|
| `--local --background` | start a hidden copy now |
| `--stop` / `--restart` | stop / restart the hidden copy |
| `--remove-autostart` | stop it and do not start at login any more |
| `--notify-test` | show a test pop-up |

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
