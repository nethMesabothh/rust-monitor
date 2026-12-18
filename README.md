# Rust Monitor

A small monitoring system written in Rust: an **agent** on each machine collects CPU, memory, disk,
network and top processes, and a **server** shows all machines in a web dashboard with history and alerts.
Built step by step to learn Rust. Scope and finish line: [doc/SCOPE.md](doc/SCOPE.md).

**Try it in one command** (needs only `cargo`): see [doc/RUNNING.md](doc/RUNNING.md).
For **your own PC** it can also run hidden at every login, show a pop-up when something is wrong,
and keep 24 hours of history (`rust-monitor-server --install-autostart`).
The dashboard shows the **top programs by CPU and by memory** (copies of one program added together),
and an alert names the program to blame. On Windows you can also just **double-click
`rust-monitor-app.exe`**: no terminal needed. It opens its own window (not a browser tab) with an icon near
the clock, a **Disk** page (what fills your drives, read only) and a **Startup** page (what starts at login). Next to a program in the top lists there is a **Close** button: it asks first, closes gently, and only your own programs can be closed. The **Disk** page can also **free up space**: temp files and caches are deleted after you tick and confirm, and big files, old downloads and copies of the same file go to the Recycle Bin (one copy always stays). Project folders (`node_modules`, Rust `target`) can be deleted, and Docker's size is shown. The page tells you when a newer version is out. A **Workspace** tab remembers which of your programs were open and where their windows were (saved every 30 seconds, on this PC only, no titles or arguments); after a restart or a crash you tick what you want and press **Restore**.

```
cargo run --release --bin rust-monitor-server -- --local
```

## How it fits together

```
  machine A ┐                                  ┌──────────────────────────────┐
  [agent]   │  HTTPS + JSON, one token each    │  rust-monitor-server         │
  machine B ├────────────────────────────────► │  - checks tokens (hashed)    │ ◄── browser
  [agent]   │  every 2 s                       │  - keeps 24 h of history     │     (React page,
  machine C ┘                                  │  - works out alerts          │      viewer token)
                                               └──────────────────────────────┘
```

| Part | Where | What it does |
|---|---|---|
| Agent | `src/main.rs`, `src/metrics.rs`, `src/monitor.rs` | Collects metrics on its own thread; terminal dashboard (Ratatui) or `--headless` for services |
| Server | `src/server.rs`, `src/bin/rust-monitor-server.rs` | Axum API over HTTPS (Rustls); admin / agent / viewer access |
| Web page | `web/` (React + TypeScript) → built into `src/web/` | Machines, alerts, charts. Embedded in the server: no Node needed to run |
| Shared types | `src/report.rs` | The JSON both sides use, so they cannot disagree |
| Services | `src/winservice.rs`, `deploy/` | Windows service, systemd units |

## How it is secured

- **Three kinds of access.** Admin key (registers or revokes agents), one token per agent (sends data),
  viewer token (reads data). Each works only for its own routes.
- **Tokens are random (256-bit)** and the server stores **only their hashes**.
- **HTTPS with a pinned certificate.** The agent trusts only the server certificate you give it, and
  refuses plain `http://` except to localhost.
- **Input is not trusted.** Body size, text length, number of machines and the report shape are limited.
- **Wrong tokens are limited:** 10 in 60 seconds from one address blocks it for 60 seconds.
- **The web page** runs under a strict Content Security Policy (no inline code); machine names are shown
  as text, never as HTML.
- **Secrets stay out of files:** the agent keeps one token in a private file; the admin key is used once.

Known limits are listed in [doc/SCOPE.md](doc/SCOPE.md) and `deploy/README.md`.

## Quality

```
cargo test                       # unit tests + end-to-end over real TLS
cargo clippy --all-targets
cd web && npm test               # page tests
```

Measured on a Windows PC (release build): the agent uses about 0.4% of one CPU core and 21 MB;
the server handled about 40,000 reports per second in a load test
(`cargo run --release --example load_test`). Tested with Rust 1.100 on Windows and Linux (Docker).

## Layout

```
src/            Rust library + the two programs (agent, server)
src/web/        the built web page (committed, so Rust-only users need no Node)
web/            React source and tests
tests/          end-to-end tests
examples/       benchmarks (collect_bench, load_test)
deploy/         systemd units and install guide
```
