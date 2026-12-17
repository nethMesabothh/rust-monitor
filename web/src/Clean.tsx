import { useCallback, useEffect, useState } from "react";
import { AuthError, getJson, postJson, type CleanStatus } from "./api";
import { bytes } from "./format";

interface Props {
  token: string;
  onAuthError: () => void;
}

const POLL_MS = 1500;

/** What could be deleted to free space. This part only MEASURES: nothing is deleted by it. */
export function Clean({ token, onAuthError }: Props) {
  const [status, setStatus] = useState<CleanStatus | null>(null);
  const [problem, setProblem] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      setStatus(await getJson<CleanStatus>("/api/v1/local/clean", token));
      setProblem(null);
    } catch (e) {
      if (e instanceof AuthError) onAuthError();
      else setProblem(`Cannot read the clean-up scan: ${(e as Error).message}`);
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

  const start = async () => {
    setProblem(null);
    try {
      setStatus(await postJson<CleanStatus>("/api/v1/local/clean/scan", token, {}));
    } catch (e) {
      if (e instanceof AuthError) onAuthError();
      else setProblem(`Could not start the scan: ${(e as Error).message}`);
      getJson<CleanStatus>("/api/v1/local/clean", token).then(setStatus).catch(() => undefined);
    }
  };

  const result = status?.result ?? null;
  return (
    <section id="clean">
      <h2>Free up space</h2>
      <p className="hint">
        Looks for files that can be deleted to free space. This scan only measures: it deletes nothing. Deleting
        frees space; it does not make your PC faster by itself.
      </p>
      <div className="actions">
        <button type="button" disabled={running} onClick={() => void start()}>Scan for files I can delete</button>
      </div>
      {problem && <p role="alert" className="error">{problem}</p>}
      {running && (
        <p className="hint" role="status">
          Scanning... {status?.items_seen.toLocaleString()} items so far. You can keep using your PC.
        </p>
      )}
      {result && (
        <>
          <p className="hint">
            {bytes(result.total_bytes)} could be deleted in total (finished {new Date(result.finished_unix * 1000).toLocaleTimeString()}).
          </p>
          {result.stopped_early && (
            <p role="alert" className="error">Stopped early (time limit). These numbers show only part of it.</p>
          )}
          <table className="plain cleanlist">
            <thead>
              <tr><th>What</th><th>Size</th><th>Files</th></tr>
            </thead>
            <tbody>
              {result.categories.map((c) => (
                <tr key={c.id}>
                  <td>
                    {c.title}
                    <div className="hint">{c.note}</div>
                  </td>
                  <td className="num-cell">{c.found ? bytes(c.bytes) : "-"}</td>
                  <td className="num-cell">{c.found ? c.files.toLocaleString() : "not found"}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </>
      )}
      {!result && !running && <p className="empty">No scan yet. Press the button above.</p>}
    </section>
  );
}
