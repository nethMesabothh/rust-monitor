import { useCallback, useEffect, useState } from "react";
import { AuthError, getJson, postJson, type FinderStatus, type FileItem } from "./api";
import { Icon, Info } from "./Icon";
import { bytes } from "./format";
import { took } from "./Disk";

interface Props {
  token: string;
  onAuthError: () => void;
}

const POLL_MS = 1500;
/** Folders of projects not touched for this long are ticked for you. */
const TICK_AFTER_DAYS = 60;

const KIND: Record<string, string> = { node_modules: "node_modules", rust_target: "Rust target" };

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

  const folders = result?.dev ?? [];
  const files = result?.files ?? [];
  const chosenFolders = folders.filter((d) => picked.has(d.id));
  const chosenFiles = files.filter((f) => picked.has(f.id));
  const chosenBytes = [...chosenFolders, ...chosenFiles].reduce((sum, d) => sum + d.bytes, 0);
  const nothingPicked = chosenFolders.length + chosenFiles.length === 0;
  const report = status?.report ?? null;
  const docker = result?.docker ?? null;
  const big = files.filter((f) => f.kind === "big");
  const downloads = files.filter((f) => f.kind === "download");
  const empty = result && folders.length === 0 && files.length === 0;

  const fileRows = (list: FileItem[]) =>
    list.map((f) => (
      <tr key={f.id}>
        <td>
          <input type="checkbox" aria-label={`Move ${f.path} to the Recycle Bin`} checked={picked.has(f.id)}
            disabled={running} onChange={() => toggle(f.id)} />
        </td>
        <td className="name" title={f.path}>{f.name}</td>
        <td className="num-cell">{bytes(f.bytes)}</td>
        <td className="num-cell">{unusedFor(f.unused_days)}</td>
      </tr>
    ));

  return (
    <section id="finder">
      <div className="sectionhead">
        <h2>Big things</h2>
        <Info>
          Looks in your user folder for big <b>node_modules</b> and Rust <b>target</b> folders (they come back with npm install
          or cargo build), big files, and old downloads. Docker is only shown, never cleaned. The search only reads. Folders
          are deleted for good. Files go to the Recycle Bin, so you can put them back. Nothing is ticked for files.
        </Info>
      </div>
      <div className="actions">
        <button type="button" className="iconbtn" disabled={running} onClick={() => void start()} aria-label="Look for big things">
          <Icon name="search" />Look
        </button>
      </div>
      {problem && <p role="alert" className="error">{problem}</p>}
      {running && (
        <p className="quietline" role="status">
          {status?.deleting ? "Deleting" : "Looking"}... {status?.items_seen.toLocaleString()} items
        </p>
      )}

      {report && !running && (
        <div className="report" role="status" aria-label="Last delete of folders and files">
          <p>
            <b>Freed {bytes(report.freed_bytes)}</b> ({took(report.seconds)}).
            {report.skipped_files > 0 && ` ${report.skipped_files.toLocaleString()} skipped (in use).`}
          </p>
          {report.items.some((i) => i.recycled) && <p className="hint">Files are in the Recycle Bin. Empty it to get the space back.</p>}
          {report.stopped_early && <p className="error">Stopped early (time limit). Run it again to do more.</p>}
          {report.refused.length > 0 && <p className="hint">Not touched (changed since the search): {report.refused.length}.</p>}
        </div>
      )}

      {result && (
        <>
          {result.stopped_early && <p role="alert" className="error">Stopped early (time limit). The list may be incomplete.</p>}
          {empty && <p className="quietline">Nothing big found in your user folder.</p>}

          {folders.length > 0 && (
            <>
              <div className="group"><Icon name="folder" />Project folders<Info>Left alone for {TICK_AFTER_DAYS}+ days are ticked. Your project files are never touched.</Info><span className="total">{bytes(folders.reduce((s, d) => s + d.bytes, 0))}</span></div>
              <table className="plain devlist">
                <tbody>
                  {folders.map((d) => (
                    <tr key={d.id}>
                      <td>
                        <input type="checkbox" aria-label={`Delete ${d.path}`} checked={picked.has(d.id)}
                          disabled={running} onChange={() => toggle(d.id)} />
                      </td>
                      <td className="name" title={d.path}>{d.project} <span className="hint">{KIND[d.kind] ?? d.kind}</span></td>
                      <td className="num-cell">{bytes(d.bytes)}</td>
                      <td className="num-cell">{unusedFor(d.unused_days)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </>
          )}

          {big.length > 0 && (
            <>
              <div className="group"><Icon name="file" />Big files<span className="total">{bytes(big.reduce((s, d) => s + d.bytes, 0))}</span></div>
              <table className="plain"><tbody>{fileRows(big)}</tbody></table>
            </>
          )}

          {downloads.length > 0 && (
            <>
              <div className="group"><Icon name="download" />Old downloads<Info>Files in Downloads not changed for 90+ days.</Info><span className="total">{bytes(downloads.reduce((s, d) => s + d.bytes, 0))}</span></div>
              <table className="plain"><tbody>{fileRows(downloads)}</tbody></table>
            </>
          )}

          {!empty && !asking && (
            <div className="actions">
              <button type="button" className="iconbtn" disabled={running || nothingPicked} onClick={() => setAsking(true)}
                aria-label={`Delete selected (${bytes(chosenBytes)})`}>
                <Icon name="trash" />Delete {bytes(chosenBytes)}
              </button>
            </div>
          )}
          {asking && (
            <div className="confirm" role="group" aria-label="Confirm delete">
              <p>
                {chosenFolders.length > 0 && `Delete ${chosenFolders.length} folder(s) for good`}
                {chosenFolders.length > 0 && chosenFiles.length > 0 && " and "}
                {chosenFiles.length > 0 && `${chosenFolders.length > 0 ? "move" : "Move"} ${chosenFiles.length} file(s) to the Recycle Bin`}
                {" "}({bytes(chosenBytes)})?
              </p>
              <div className="actions">
                <button type="button" onClick={() => void remove()} aria-label="Yes, delete these">Yes</button>
                <button type="button" className="quiet" onClick={() => setAsking(false)}>Cancel</button>
              </div>
            </div>
          )}

          {docker && (docker.disk_files.length > 0 || docker.usage.length > 0) && (
            <>
              <div className="group">
                <Icon name="box" />Docker
                <Info>
                  Only shown, never cleaned here. Cleaning inside Docker (<code>docker image prune</code>, <code>docker builder prune</code>)
                  frees space inside its disk file, but the file stays big on your drive. To get the space back: quit Docker
                  Desktop, run <code>wsl --shutdown</code>, then shrink the file (search "shrink docker_data.vhdx").
                </Info>
                <span className="total">{bytes(docker.disk_files.reduce((s, f) => s + f.bytes, 0))}</span>
              </div>
              {docker.usage.length > 0 && (
                <table className="plain dockerlist">
                  <thead><tr><th>Inside Docker</th><th>Size</th><th>Could be cleaned</th></tr></thead>
                  <tbody>
                    {docker.usage.map((u) => (
                      <tr key={u.type}><td>{u.type}</td><td className="num-cell">{u.size}</td><td className="num-cell">{u.reclaimable}</td></tr>
                    ))}
                  </tbody>
                </table>
              )}
            </>
          )}
        </>
      )}
      {!result && !running && <p className="quietline">Nothing searched yet.</p>}
    </section>
  );
}
