import { useCallback, useEffect, useState } from "react";
import { AuthError, getJson, postJson, type FinderStatus } from "./api";
import { bytes } from "./format";
import { took } from "./Disk";

interface Props {
  token: string;
  onAuthError: () => void;
}

const POLL_MS = 1500;
/** Folders of projects not touched for this long are ticked for you. */
const TICK_AFTER_DAYS = 60;

const KIND: Record<string, string> = { node_modules: "node_modules", rust_target: "Rust build (target)" };

/** "3 days", "5 months", "2 years": how long the project has been left alone. */
export function unusedFor(days: number): string {
  if (days < 1) return "today";
  if (days < 60) return `${days} day${days === 1 ? "" : "s"}`;
  if (days < 730) return `${Math.round(days / 30)} months`;
  return `${Math.round(days / 365)} years`;
}

/**
 * Big folders you may not need (node_modules, Rust target) and the size of Docker's disk file.
 * The search only reads. Folders are deleted only when you tick them, press Delete and confirm.
 * The page sends ids from the last search, never paths.
 */
export function Finder({ token, onAuthError }: Props) {
  const [status, setStatus] = useState<FinderStatus | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [picked, setPicked] = useState<Set<number>>(new Set());
  const [asking, setAsking] = useState(false);

  const load = useCallback(async () => {
    try {
      setStatus(await getJson<FinderStatus>("/api/v1/local/finder", token));
      setProblem(null);
    } catch (e) {
      if (e instanceof AuthError) onAuthError();
      else setProblem(`Cannot read the search: ${(e as Error).message}`);
    }
  }, [token, onAuthError]);

  useEffect(() => {
    void load();
  }, [load]);

  const running = status?.running ?? false;
  useEffect(() => {
    if (!running) return;
    const timer = setInterval(() => void load(), POLL_MS);
    return () => clearInterval(timer);
  }, [running, load]);

  const result = status?.result ?? null;
  const scanId = result?.scan_id;
  useEffect(() => {
    if (!result) return;
    setPicked(new Set(result.dev.filter((d) => d.unused_days >= TICK_AFTER_DAYS).map((d) => d.id)));
    setAsking(false);
    // only when a different search result arrives
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [scanId]);

  const refresh = () => getJson<FinderStatus>("/api/v1/local/finder", token).then(setStatus).catch(() => undefined);

  const start = async () => {
    setProblem(null);
    try {
      setStatus(await postJson<FinderStatus>("/api/v1/local/finder/scan", token, {}));
    } catch (e) {
      if (e instanceof AuthError) onAuthError();
      else setProblem(`Could not start the search: ${(e as Error).message}`);
      void refresh();
    }
  };

  const remove = async () => {
    if (!result) return;
    setProblem(null);
    setAsking(false);
    try {
      setStatus(await postJson<FinderStatus>("/api/v1/local/finder/delete", token, { scan_id: result.scan_id, ids: [...picked], confirm: true }));
    } catch (e) {
      if (e instanceof AuthError) onAuthError();
      else setProblem(`Could not delete: ${(e as Error).message}`);
      void refresh();
    }
  };

  const toggle = (id: number) =>
    setPicked((old) => {
      const next = new Set(old);
      if (!next.delete(id)) next.add(id);
      return next;
    });

  const chosen = result?.dev.filter((d) => picked.has(d.id)) ?? [];
  const chosenBytes = chosen.reduce((sum, d) => sum + d.bytes, 0);
  const report = status?.report ?? null;
  const docker = result?.docker ?? null;

  return (
    <section id="finder">
      <h2>Big folders you may not need</h2>
      <p className="hint">
        Looks in your user folder for <b>node_modules</b> and Rust <b>target</b> folders (they come back by themselves with
        npm install or cargo build) and shows how big Docker is. The search only reads. Folders are deleted only when you
        tick them, press Delete and confirm.
      </p>
      <div className="actions">
        <button type="button" disabled={running} onClick={() => void start()}>Look for big folders</button>
      </div>
      {problem && <p role="alert" className="error">{problem}</p>}
      {running && (
        <p className="hint" role="status">
          {status?.deleting ? "Deleting" : "Looking"}... {status?.items_seen.toLocaleString()} items so far. You can keep using your PC.
        </p>
      )}

      {report && !running && (
        <div className="report" role="status" aria-label="Last delete of folders">
          <p>
            <b>Deleted {bytes(report.freed_bytes)}</b> from {report.items.filter((i) => i.removed).length} folder(s) ({took(report.seconds)}).
            {report.skipped_files > 0 && ` ${report.skipped_files.toLocaleString()} file(s) were skipped because they are in use.`}
          </p>
          {report.stopped_early && <p className="error">Stopped early (time limit). Run it again to delete more.</p>}
          {report.refused.length > 0 && <p className="hint">Not touched (no longer a project folder): {report.refused.join(", ")}.</p>}
        </div>
      )}

      {result && (
        <>
          {result.stopped_early && (
            <p role="alert" className="error">Stopped early (time limit). The list may be incomplete.</p>
          )}
          {result.dev.length === 0 ? (
            <p className="hint">No big node_modules or Rust target folders found in your user folder.</p>
          ) : (
            <>
              <p className="hint">
                {bytes(result.dev.reduce((s, d) => s + d.bytes, 0))} in {result.dev.length} folder(s). Folders of projects left
                alone for {TICK_AFTER_DAYS}+ days are ticked. The project files themselves are never touched.
              </p>
              <table className="plain devlist">
                <thead>
                  <tr><th>Delete?</th><th>Project</th><th>Size</th><th>Left alone</th></tr>
                </thead>
                <tbody>
                  {result.dev.map((d) => (
                    <tr key={d.id}>
                      <td>
                        <input type="checkbox" aria-label={`Delete ${d.path}`} checked={picked.has(d.id)}
                          disabled={running} onChange={() => toggle(d.id)} />
                      </td>
                      <td>
                        {d.project} <span className="hint">({KIND[d.kind] ?? d.kind})</span>
                        <div className="path" title={d.path}>{d.path}</div>
                      </td>
                      <td className="num-cell">{bytes(d.bytes)}</td>
                      <td className="num-cell">{unusedFor(d.unused_days)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
              {!asking ? (
                <div className="actions">
                  <button type="button" disabled={running || chosen.length === 0} onClick={() => setAsking(true)}>
                    Delete selected folders ({bytes(chosenBytes)})
                  </button>
                </div>
              ) : (
                <div className="confirm" role="group" aria-label="Confirm delete of folders">
                  <p>
                    Delete {chosen.length} folder(s), {bytes(chosenBytes)} in total? This cannot be undone. You can bring them
                    back with npm install or cargo build.
                  </p>
                  <div className="actions">
                    <button type="button" onClick={() => void remove()}>Yes, delete these folders</button>
                    <button type="button" className="quiet" onClick={() => setAsking(false)}>Cancel</button>
                  </div>
                </div>
              )}
            </>
          )}

          {docker && (
            <div className="docker">
              <h3>Docker</h3>
              {docker.disk_files.length === 0 && docker.usage.length === 0 ? (
                <p className="hint">Docker's disk file was not found on this PC.</p>
              ) : (
                <>
                  {docker.disk_files.map((f) => (
                    <p key={f.path}>Docker's disk file is <b>{bytes(f.bytes)}</b> <span className="hint">({f.path})</span></p>
                  ))}
                  {docker.usage.length > 0 && (
                    <table className="plain dockerlist">
                      <thead>
                        <tr><th>Inside Docker</th><th>Count</th><th>Size</th><th>Could be cleaned</th></tr>
                      </thead>
                      <tbody>
                        {docker.usage.map((u) => (
                          <tr key={u.type}>
                            <td>{u.type}</td>
                            <td className="num-cell">{u.total}</td>
                            <td className="num-cell">{u.size}</td>
                            <td className="num-cell">{u.reclaimable}</td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  )}
                  <p className="hint">
                    This page only shows Docker, it does not clean it. Cleaning inside Docker (for example the commands
                    <code> docker image prune</code> and <code>docker builder prune</code>) frees space inside the disk file, but
                    the file itself stays big on your drive. To get the space back: quit Docker Desktop, run
                    <code> wsl --shutdown</code>, then shrink the file (search for "shrink docker_data.vhdx").
                  </p>
                </>
              )}
            </div>
          )}
        </>
      )}
      {!result && !running && <p className="empty">Nothing searched yet. Press the button above.</p>}
    </section>
  );
}
