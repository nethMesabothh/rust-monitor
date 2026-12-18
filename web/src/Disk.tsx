import { useCallback, useEffect, useState } from "react";
import { AuthError, getJson, postJson, type DiskStatus, type Report, type SizeEntry } from "./api";
import { bytes } from "./format";
import { Clean } from "./Clean";
import { Finder } from "./Finder";
import { Search } from "lucide-react";
import { Input } from "@/components/ui/input";
import { Meter } from "./Meter";

interface Props {
  token: string;
  onAuthError: () => void;
  /** Also show "Free up space" (delete caches and temp files). */
  clean?: boolean;
  /** Also show "Big folders you may not need". */
  finder?: boolean;
}

const POLL_MS = 1500;

/** Which folders and files use the most space. Shows only: there is no delete button on purpose. */
export function Disk({ token, onAuthError, clean = false, finder = false }: Props) {
  const [status, setStatus] = useState<DiskStatus | null>(null);
  const [drives, setDrives] = useState<Report["metrics"]["drives"]>(undefined);
  const [problem, setProblem] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      setStatus(await getJson<DiskStatus>("/api/v1/local/disk", token));
      setProblem(null);
    } catch (e) {
      if (e instanceof AuthError) onAuthError();
      else setProblem(`Cannot read the disk scan: ${(e as Error).message}`);
    }
  }, [token, onAuthError]);

  useEffect(() => {
    void load();
    // The drives of this PC (the built-in agent has the fixed id "local"). Optional: no drives = no table.
    getJson<Report>("/api/v1/hosts/local", token)
      .then((r) => setDrives(r.metrics.drives))
      .catch((e) => e instanceof AuthError && onAuthError());
  }, [load, token, onAuthError]);

  // While a scan runs, ask for progress.
  const running = status?.running ?? false;
  useEffect(() => {
    if (!running) return;
    const timer = setInterval(() => void load(), POLL_MS);
    return () => clearInterval(timer);
  }, [running, load]);

  const start = async (root: "home" | "system") => {
    setProblem(null);
    try {
      setStatus(await postJson<DiskStatus>("/api/v1/local/disk/scan", token, { root }));
    } catch (e) {
      if (e instanceof AuthError) onAuthError();
      else setProblem(`Could not start the scan: ${(e as Error).message}`);
      // Refresh what is shown (a scan may be running), but keep the error message on screen.
      getJson<DiskStatus>("/api/v1/local/disk", token).then(setStatus).catch(() => undefined);
    }
  };

  const result = status?.result ?? null;
  return (
    <section id="disk">
      {drives && drives.length > 0 && (
        <>
        <h2>Drives</h2>
        <table className="plain">
          <thead>
            <tr><th>Drive</th><th>Used</th><th>Full</th></tr>
          </thead>
          <tbody>
            {drives.map((d) => (
              <tr key={d.name}>
                <td>{d.name}</td>
                <td className="num-cell">{bytes(d.used)} of {bytes(d.total)}</td>
                <td><Meter value={d.total > 0 ? (d.used * 100) / d.total : 0} /></td>
              </tr>
            ))}
          </tbody>
        </table>
        </>
      )}

      {/* 1. quick wins you can delete, 2. dig deeper to see what fills the disk */}
      {clean && <Clean token={token} onAuthError={onAuthError} />}
      {finder && <Finder token={token} onAuthError={onAuthError} />}

      <h2>What fills my disk?</h2>
      <p className="hint">
        Looks at folder and file sizes only. It never opens, changes or deletes anything. It runs at the lowest
        priority, one scan at a time, and stops after 2 minutes.
      </p>

      <div className="actions">
        <button type="button" disabled={running} onClick={() => void start("home")}>Scan my user folder</button>
        <button type="button" disabled={running} onClick={() => void start("system")}>Scan the whole system drive (slower)</button>
      </div>

      {problem && <p role="alert" className="error">{problem}</p>}
      {running && (
        <p className="hint" role="status">
          Scanning the {status?.root === "system" ? "system drive" : "user folder"}... {status?.entries_seen.toLocaleString()} items so far.
          You can keep using your PC.
        </p>
      )}

      {result && (
        <>
          <h3>Result for {result.root}</h3>
          <p className="hint">
            {bytes(result.total_bytes)} counted in {result.entries_seen.toLocaleString()} items, {took(result.seconds)}
            {" "}(finished {new Date(result.finished_unix * 1000).toLocaleTimeString()}).
            {result.skipped > 0 && ` ${result.skipped.toLocaleString()} item(s) could not be read.`}
          </p>
          {result.stopped_early && (
            <p role="alert" className="error">
              Stopped early: {result.stopped_early}. These numbers show only part of the disk.
            </p>
          )}
          <Sizes title="Biggest folders" rows={result.folders} total={result.total_bytes} />
          <Sizes title="Biggest files" rows={result.files} total={result.total_bytes} />
        </>
      )}
      {!result && !running && <p className="empty">No scan yet. Press a button above.</p>}
    </section>
  );
}

/** "12 s" or "1 min 5 s": a scan lasts seconds to two minutes. */
export function took(seconds: number): string {
  const s = Math.max(0, Math.round(seconds));
  return s < 60 ? `${s} s` : `${Math.floor(s / 60)} min ${s % 60} s`;
}

function Sizes({ title, rows, total }: { title: string; rows: SizeEntry[]; total: number }) {
  const [query, setQuery] = useState("");
  const q = query.trim().toLowerCase();
  const shown = q ? rows.filter((r) => r.path.toLowerCase().includes(q)) : rows;
  return (
    <>
      <h3>{title}</h3>
      {rows.length > 2 && (
        <div className="listtools">
          <span className="searchbox">
            <Search size={14} strokeWidth={1.6} aria-hidden="true" />
            <Input type="search" className="h-8 w-52 pl-8 text-sm" placeholder="Search" aria-label={`Search ${title.toLowerCase()}`} value={query} onChange={(e) => setQuery(e.target.value)} />
          </span>
          {q && <span className="hint">{shown.length} of {rows.length}</span>}
        </div>
      )}
      <div className="scrollbox">
        <table className="plain sizes">
          <thead>
            <tr><th>Path</th><th>Size</th><th>Share</th></tr>
          </thead>
          <tbody>
            {shown.length === 0 && <tr><td className="empty" colSpan={3}>Nothing found.</td></tr>}
            {shown.map((r) => (
              <tr key={r.path}>
                <td className="path" title={r.path}>{r.path}</td>
                <td className="num-cell">{bytes(r.bytes)}</td>
                <td><Meter value={total > 0 ? Math.min(100, (r.bytes * 100) / total) : 0} /></td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </>
  );
}
