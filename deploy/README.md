# Running Rust Monitor as a background service

Build the programs first: `cargo build --release`. They are in `target/release/`.

> The service files in this folder, and the Windows service, were written and compiled but
> **not run as real services by their author**. Test them on a spare machine first.

## Windows (agent)

Open PowerShell **as administrator**:

```powershell
$env:RUST_MONITOR_ENROLL_KEY = "<the server's admin key>"
.\rust-monitor.exe service install --server https://monitor.example.com:8443 --ca-cert C:\path\to\cert.pem
```

What it does: locks `C:\ProgramData\rust-monitor\agent` so only administrators, SYSTEM and the
service account can read it; registers this machine; creates the service `RustMonitorAgent`
(starts at boot, runs as `LocalService`); starts it. The admin key is used once and not stored.

* Log: `C:\ProgramData\rust-monitor\agent\agent.log` (rotates at 1 MB)
* Status: `Get-Service RustMonitorAgent`
* Remove: `.\rust-monitor.exe service uninstall`
* If metrics are missing under `LocalService`, try: `sc.exe config RustMonitorAgent obj= LocalSystem`

## Linux (agent)

```sh
sudo install -m 0755 target/release/rust-monitor /usr/local/bin/
sudo useradd --system --no-create-home --shell /usr/sbin/nologin rust-monitor
sudo install -d -m 0755 /etc/rust-monitor
sudo install -d -m 0700 -o rust-monitor -g rust-monitor /var/lib/rust-monitor

# settings, no secrets:
sudo tee /etc/rust-monitor/agent.env <<'EOF'
RUST_MONITOR_SERVER=https://monitor.example.com:8443
RUST_MONITOR_CA_CERT=/etc/rust-monitor/server-cert.pem
EOF
sudo cp cert.pem /etc/rust-monitor/server-cert.pem     # the server's certificate

# register once (the admin key is typed here and never saved):
sudo -u rust-monitor env $(cat /etc/rust-monitor/agent.env | xargs) \
  RUST_MONITOR_CREDENTIALS=/var/lib/rust-monitor/credentials.json \
  RUST_MONITOR_ENROLL_KEY='<admin key>' /usr/local/bin/rust-monitor --headless --enroll-only

sudo cp deploy/systemd/rust-monitor-agent.service /etc/systemd/system/
sudo systemctl daemon-reload && sudo systemctl enable --now rust-monitor-agent
journalctl -u rust-monitor-agent -f
```

## Linux (server)

```sh
sudo install -m 0755 target/release/rust-monitor-server /usr/local/bin/
sudo useradd --system --no-create-home --shell /usr/sbin/nologin rust-monitor-server
sudo install -d -m 0755 /etc/rust-monitor
sudo install -m 0600 /dev/null /etc/rust-monitor/server.env      # root only
sudo tee /etc/rust-monitor/server.env <<EOF
RUST_MONITOR_BIND=0.0.0.0:8443
RUST_MONITOR_ADMIN_KEY=$(head -c 32 /dev/urandom | xxd -p -c 64)
RUST_MONITOR_VIEWER_TOKEN=$(head -c 32 /dev/urandom | xxd -p -c 64)
RUST_MONITOR_TLS_NAMES=monitor.example.com
EOF
sudo cp deploy/systemd/rust-monitor-server.service /etc/systemd/system/
sudo systemctl daemon-reload && sudo systemctl enable --now rust-monitor-server
```

For production, use a real certificate: set `RUST_MONITOR_TLS_CERT` and `RUST_MONITOR_TLS_KEY`.
Open port 8443 only to the networks that need it.
