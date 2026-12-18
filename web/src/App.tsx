import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { AuthError, getJson, postJson, type AlertRow, type HostSummary, type LocalInfo, type UpdateInfo } from "./api";
import { Detail } from "./Detail";
import { Disk } from "./Disk";
import { Workspace } from "./Workspace";
import { age } from "./format";
import { Meter } from "./Meter";
import { Startup } from "./Startup";

const REFRESH_MS = 2000;

interface Props {
  /** A token that came from the `#token=` link, if any. */
  initialToken?: string | null;
}

export default function App({ initialToken = null }: Props) {
  const [token, setToken] = useState<string | null>(initialToken);
  const [hosts, setHosts] = useState<HostSummary[] | null>(null);
  const [alerts, setAlerts] = useState<AlertRow[]>([]);
  const [selected, setSelected] = useState<string | null>(null);
  // Personal-mode tools (null = not offered; the call is a 404 in multi-machine mode).
  const [tools, setTools] = useState<LocalInfo | null>(null);
  const [update, setUpdate] = useState<UpdateInfo | null>(null);
  const opened = useRef(false);
  const [tab, setTab] = useState<"machines" | "startup" | "disk" | "workspace">("machines");
  const [message, setMessage] = useState<{ text: string; error: boolean }>({
    text: "Paste the viewer token printed by the server. It stays in this page's memory only and is never saved.",
    error: false,
  });

  const logOut = useCallback((text: string) => {
    setToken(null);
    setHosts(null);
    setSelected(null);
    setMessage({ text, error: true });
  }, []);
  const onAuthError = useCallback(() => logOut("Wrong or expired viewer token."), [logOut]);

  useEffect(() => {
    if (!token) return;
    let stopped = false;
    const load = async () => {
      try {
        const [h, a] = await Promise.all([
          getJson<HostSummary[]>("/api/v1/hosts", token),
          getJson<AlertRow[]>("/api/v1/alerts", token),
        ]);
        if (stopped) return;
        setHosts(h);
        setAlerts(a);
        setMessage({ text: `Updated ${new Date().toLocaleTimeString()}. Refreshes every 2 seconds.`, error: false });
      } catch (e) {
        if (stopped) return;
        if (e instanceof AuthError) onAuthError();
        else setMessage({ text: `Cannot reach the server: ${(e as Error).message}`, error: true });
      }
    };
    void load();
    const timer = setInterval(load, REFRESH_MS);
    return () => {
      stopped = true;
      clearInterval(timer);
    };
  }, [token, onAuthError]);

  useEffect(() => {
    if (!token) {
      setTools(null);
      setTab("machines");
      return;
    }
    let stopped = false;
    getJson<LocalInfo>("/api/v1/local/info", token)
      .then((info) => !stopped && setTools(info))
      .catch(() => !stopped && setTools(null)); // not offered: no tabs
    return () => {
      stopped = true;
    };
  }, [token]);

  // Personal mode: is a newer version out? (asked once; the server asks GitHub at most every 6 hours)
  useEffect(() => {
    if (!token || !tools) {
      setUpdate(null);
      return;
    }
    let stopped = false;
    getJson<UpdateInfo>("/api/v1/local/update", token)
      .then((u) => !stopped && setUpdate(u))
      .catch(() => !stopped && setUpdate(null)); // the update note is optional: never an error
    return () => {
      stopped = true;
    };
  }, [token, tools]);

  // A machine that was revoked disappears from the list: close its detail view.
  useEffect(() => {
    if (hosts && selected && !hosts.some((h) => h.agent_id === selected)) setSelected(null);
  }, [hosts, selected]);

  // Personal mode has one PC: open its charts straight away.
  useEffect(() => {
    if (tools && hosts && hosts.length === 1 && selected === null && !opened.current) {
      opened.current = true;
      setSelected(hosts[0].agent_id);
    }
  }, [tools, hosts, selected]);

  const submit = (ev: FormEvent<HTMLFormElement>) => {
    ev.preventDefault();
    const form = ev.currentTarget;
    const value = new FormData(form).get("token");
    form.reset();
    if (typeof value === "string" && value.trim()) setToken(value.trim());
  };

  return (
    <>
      <header>
        <h1>Rust Monitor</h1>
        {!token && (
          <form onSubmit={submit}>
            <label htmlFor="token">Viewer token</label>
            <input id="token" name="token" type="password" autoComplete="off" required placeholder="paste the viewer token" />
            <button type="submit">Connect</button>
          </form>
        )}
      </header>

      {/* Only problems are announced to screen readers. The "Updated 9:33:15" text changes
          every 2 seconds and must not be read out each time. */}
      <p id="status" role={message.error ? "alert" : undefined} className={message.error ? "error" : ""}>
        {message.text}
      </p>

      {update?.newer && (
        <p className="update">
          Version {update.latest} is out (you have {update.current}).{" "}
          <button type="button" className="small"
            onClick={() => void postJson("/api/v1/local/update/open", token!, {}).catch(() => undefined)}>
            Open the download page
          </button>
        </p>
      )}

      {token && tools && (tools.startup || tools.disk || tools.workspace) && (
        <nav className="tabs" aria-label="Pages">
          <button type="button" aria-current={tab === "machines" ? "page" : undefined} onClick={() => setTab("machines")}>
            Machines
          </button>
          {tools.disk && (
            <button type="button" aria-current={tab === "disk" ? "page" : undefined} onClick={() => setTab("disk")}>
              Disk
            </button>
          )}
          {tools.workspace && (
            <button type="button" aria-current={tab === "workspace" ? "page" : undefined} onClick={() => setTab("workspace")}>
              Workspace
            </button>
          )}
          {tools.startup && (
            <button type="button" aria-current={tab === "startup" ? "page" : undefined} onClick={() => setTab("startup")}>
              Startup
            </button>
          )}
        </nav>
      )}

      {token && tools?.workspace && tab === "workspace" && <Workspace token={token} onAuthError={onAuthError} />}
      {token && tools?.startup && tab === "startup" && <Startup token={token} onAuthError={onAuthError} />}
      {token && tools?.disk && tab === "disk" && <Disk token={token} onAuthError={onAuthError} clean={tools.clean === true} finder={tools.finder === true} />}

      {hosts && tab === "machines" && (
        <>
          <section>
            <ul id="alerts">
              {alerts.length === 0 && <li className="none">No active alerts.</li>}
              {alerts.map((a, i) => (
                <li key={`${a.agent_id}-${a.kind}-${i}`} className={a.kind}>
                  <b>{a.hostname}</b> - {a.message} (for {a.since_secs}s)
                </li>
              ))}
            </ul>
          </section>

          {/* Personal mode with one PC: its details are already open, so the list would only repeat them. */}
          {!(tools && hosts.length === 1) && (
          <section>
            <h2>Machines <small>click one for charts</small></h2>
            <table>
              <thead>
                <tr><th>Status</th><th>Machine</th><th>OS</th><th>CPU</th><th>Memory</th><th>Disk</th><th>Last seen</th></tr>
              </thead>
              <tbody>
                {hosts.length === 0 && (
                  <tr><td className="empty" colSpan={7}>No machine has reported yet.</td></tr>
                )}
                {hosts.map((h) => (
                  <tr
                    key={h.agent_id}
                    className={h.agent_id === selected ? "selected" : ""}
                    tabIndex={0}
                    onClick={() => setSelected(h.agent_id)}
                    onKeyDown={(ev) => {
                      if (ev.key === "Enter" || ev.key === " ") {
                        ev.preventDefault();
                        setSelected(h.agent_id);
                      }
                    }}
                  >
                    <td><span className={`badge ${h.status}`}>{h.status.toUpperCase()}</span></td>
                    <td>{h.hostname}</td>
                    <td>{h.os}</td>
                    <td><Meter value={h.cpu_percent} /></td>
                    <td><Meter value={h.mem_percent} /></td>
                    <td><Meter value={h.disk_percent} /></td>
                    <td className="num-cell">{age(h.last_seen_secs)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </section>
          )}
        </>
      )}

      {token && selected && tab === "machines" && <Detail agentId={selected} token={token} onAuthError={onAuthError}
          canClose={tools !== null} alerts={alerts.filter((a) => a.agent_id === selected)} />}
    </>
  );
}
