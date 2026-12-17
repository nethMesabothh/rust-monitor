import { useCallback, useEffect, useState } from "react";
import { AuthError, getJson, postJson, type StartupEntry, type StartupList } from "./api";

interface Props {
  token: string;
  onAuthError: () => void;
}

/** What starts when you log in. Switching only flips Windows' own on/off flag: nothing is deleted. */
export function Startup({ token, onAuthError }: Props) {
  const [list, setList] = useState<StartupList | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      setList(await getJson<StartupList>("/api/v1/local/startup", token));
      setProblem(null);
    } catch (e) {
      if (e instanceof AuthError) onAuthError();
      else setProblem(`Cannot read the startup list: ${(e as Error).message}`);
    }
  }, [token, onAuthError]);

  useEffect(() => {
    void load();
  }, [load]);

  const toggle = async (entry: StartupEntry) => {
    setBusy(entry.id);
    setProblem(null);
    try {
      const changed = await postJson<StartupEntry>("/api/v1/local/startup/toggle", token, {
        id: entry.id,
        enabled: !entry.enabled,
      });
      setList((old) => old && { ...old, entries: old.entries.map((e) => (e.id === changed.id ? changed : e)) });
    } catch (e) {
      if (e instanceof AuthError) onAuthError();
      else setProblem(`Could not change "${entry.name}": ${(e as Error).message}`);
    } finally {
      setBusy(null);
    }
  };

  if (!list) {
    return <section id="startup">{problem ? <p role="alert" className="error">{problem}</p> : <p className="empty">Loading...</p>}</section>;
  }
  if (!list.supported) {
    return <section id="startup"><p className="empty">The startup list is only available on Windows.</p></section>;
  }

  const on = list.entries.filter((e) => e.enabled).length;
  return (
    <section id="startup">
      <h2>Starts at login <small>({on} on of {list.entries.length})</small></h2>
      <p className="hint">
        Turning an entry off only stops it from starting at login. Nothing is deleted, and you can turn it on again.
        Scheduled tasks and services are not listed here.
      </p>
      {problem && <p role="alert" className="error">{problem}</p>}
      <table className="plain">
        <thead>
          <tr><th>Program</th><th>Command</th><th>From</th><th>At login</th></tr>
        </thead>
        <tbody>
          {list.entries.length === 0 && <tr><td className="empty" colSpan={4}>Nothing starts at login.</td></tr>}
          {list.entries.map((e) => (
            <tr key={e.id}>
              <td>{e.name}</td>
              <td className="cmd" title={e.command}>{e.command}</td>
              <td>{e.source}</td>
              <td>
                {e.can_toggle ? (
                  <button type="button" disabled={busy === e.id} onClick={() => void toggle(e)}
                    aria-label={`${e.enabled ? "Turn off" : "Turn on"} ${e.name}`}>
                    {e.enabled ? "On: turn off" : "Off: turn on"}
                  </button>
                ) : (
                  <span title={e.note ?? ""}>{e.enabled ? "On" : "Off"}{e.note ? " (locked)" : ""}</span>
                )}
                {!e.can_toggle && e.note && <div className="hint">{e.note}</div>}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </section>
  );
}
