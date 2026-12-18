import { useCallback, useEffect, useState } from "react";
import { AuthError, getJson, postJson, type CleanCategory, type CleanStatus } from "./api";
import { bytes } from "./format";
import { took } from "./Disk";
import { Icon, Info } from "./Icon";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";

interface Props {
  token: string;
  onAuthError: () => void;
}

const POLL_MS = 1500;

/**
 * Free up space. The scan only measures. Deleting happens only when you tick things, press Delete and confirm.
 * The page sends the ids of the ticked lines, never a path: the server knows the places.
 */
export function Clean({ token, onAuthError }: Props) {
  const [status, setStatus] = useState<CleanStatus | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [asking, setAsking] = useState(false);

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

  // A new measurement: tick the lines that are meant to be ticked by default.
  const result = status?.result ?? null;
  const finished = result?.finished_unix;
  useEffect(() => {
    if (!result) return;
    setPicked(new Set(result.categories.filter((c) => c.default_on && c.found && c.bytes > 0).map((c) => c.id)));
    setAsking(false);
    // only when a different measurement arrives
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [finished]);

  const refresh = () => getJson<CleanStatus>("/api/v1/local/clean", token).then(setStatus).catch(() => undefined);

  const start = async () => {
    setProblem(null);
    try {
      setStatus(await postJson<CleanStatus>("/api/v1/local/clean/scan", token, {}));
    } catch (e) {
      if (e instanceof AuthError) onAuthError();
      else setProblem(`Could not start the scan: ${(e as Error).message}`);
      void refresh();
    }
  };

  const remove = async () => {
    setProblem(null);
    setAsking(false);
    try {
      setStatus(await postJson<CleanStatus>("/api/v1/local/clean/delete", token, { ids: [...picked], confirm: true }));
    } catch (e) {
      if (e instanceof AuthError) onAuthError();
      else setProblem(`Could not delete: ${(e as Error).message}`);
      void refresh();
    }
  };

  const toggle = (id: string) =>
    setPicked((old) => {
      const next = new Set(old);
      if (!next.delete(id)) next.add(id);
      return next;
    });

  const chosen: CleanCategory[] = result?.categories.filter((c) => picked.has(c.id)) ?? [];
  const chosenBytes = chosen.reduce((sum, c) => sum + c.bytes, 0);
  const report = status?.report ?? null;

  return (
    <section id="clean">
      <div className="sectionhead">
        <h2>Free up space</h2>
        <Info>
          The scan only measures. Files are deleted only when you tick them, press Delete and confirm. Deleting frees
          space; it does not make your PC faster by itself. Files that a program is using are skipped.
        </Info>
      </div>
      <div className="actions">
        <Button type="button" variant="outline" size="sm" disabled={running} onClick={() => void start()} aria-label="Scan for files I can delete">
          <Icon name="search" />Scan
        </Button>
      </div>
      {problem && <p role="alert" className="error">{problem}</p>}
      {running && (
        <p className="hint" role="status">
          {status?.deleting ? "Deleting" : "Scanning"}... {status?.items_seen.toLocaleString()} items so far. You can keep using your PC.
        </p>
      )}

      {report && !running && (
        <div className="report" role="status" aria-label="Last delete">
          <p>
            <b>Deleted {bytes(report.freed_bytes)}</b> ({report.deleted_files.toLocaleString()} files, {took(report.seconds)}).
            {report.skipped_files > 0 && ` ${report.skipped_files.toLocaleString()} file(s) were skipped because they are in use or protected.`}
          </p>
          {report.stopped_early && <p className="error">Stopped early (time limit). Run it again to delete more.</p>}
          {report.refused.length > 0 && <p className="hint">Not touched (not a safe place): {report.refused.join(", ")}.</p>}
          <ul>
            {report.items.map((i) => (
              <li key={i.id}>{i.title}: {bytes(i.freed_bytes)} deleted{i.skipped_files > 0 ? `, ${i.skipped_files.toLocaleString()} skipped` : ""}</li>
            ))}
          </ul>
        </div>
      )}

      {result && (
        <>
          <p className="quietline">
            {bytes(result.total_bytes)} could be deleted in total.
          </p>
          {result.stopped_early && (
            <p role="alert" className="error">Stopped early (time limit). These numbers show only part of it.</p>
          )}
          <table className="plain picklist cleanlist">
            <thead>
              <tr><th></th><th>What</th><th>Size</th><th>Files</th></tr>
            </thead>
            <tbody>
              {result.categories.map((c) => (
                <tr key={c.id}>
                  <td>
                    <Checkbox aria-label={`Delete ${c.title}`} checked={picked.has(c.id)} disabled={running || !c.found || c.bytes === 0} onCheckedChange={() => toggle(c.id)} />
                  </td>
                  <td>
                    {c.title}<Info>{c.note}</Info>
                  </td>
                  <td className="num-cell">{c.found ? bytes(c.bytes) : "-"}</td>
                  <td className="num-cell">{c.found ? c.files.toLocaleString() : "not found"}</td>
                </tr>
              ))}
            </tbody>
          </table>

          <div className="actions">
            <Button type="button" variant="outline" size="sm" disabled={running || chosen.length === 0} onClick={() => setAsking(true)}
              aria-label={`Delete selected files (${bytes(chosenBytes)})`}>
              <Icon name="trash" />Delete {bytes(chosenBytes)}
            </Button>
          </div>
          <AlertDialog open={asking} onOpenChange={setAsking}>
            <AlertDialogContent>
              <AlertDialogHeader>
                <AlertDialogTitle>Delete these files?</AlertDialogTitle>
                <AlertDialogDescription>
                  {`Delete ${bytes(chosenBytes)} from: ${chosen.map((c) => c.title).join(", ")}? This cannot be undone.`}
                </AlertDialogDescription>
              </AlertDialogHeader>
              <AlertDialogFooter>
                <AlertDialogCancel>Cancel</AlertDialogCancel>
                <AlertDialogAction onClick={() => void remove()} aria-label="Yes, delete these files">Yes</AlertDialogAction>
              </AlertDialogFooter>
            </AlertDialogContent>
          </AlertDialog>
        </>
      )}
      {!result && !running && <p className="quietline">Nothing measured yet.</p>}
    </section>
  );
}
