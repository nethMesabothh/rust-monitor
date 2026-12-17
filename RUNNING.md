# How to run Rust Monitor

You need Rust (`cargo`). Nothing else.

## The easy way: one command

```
cargo run --release --bin rust-monitor-server -- --local
```

Your browser opens with the dashboard, already logged in, showing **this PC**.
Press `Ctrl+C` in the terminal to stop. (Plain HTTP, this PC only: that is why it needs no certificate.)

If the port is busy: `RUST_MONITOR_BIND=127.0.0.1:8081` before the command (Git Bash: `export ...`).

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
