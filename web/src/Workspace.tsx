import { useCallback, useEffect, useState } from "react";
import { AuthError, getJson, postJson, type RestoreStatus, type WorkspaceView } from "./api";
import { Button } from "@/components/ui/button";
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Checkbox } from "@/components/ui/checkbox";
import { Icon, Info } from "./Icon";
import { ListBox } from "./PickList";

interface Props {
  token: string;
  onAuthError: () => void;
}

/** "Dec 17, 2026, 5:32 PM" in the person's own language and time zone. */
export function when(unix: number): string {
  return new Date(unix * 1000).toLocaleString([], { dateStyle: "medium", timeStyle: "short" });
}

const plural = (n: number, one: string, many = `${one}s`) => `${n.toLocaleString()} ${n === 1 ? one : many}`;

const POLL_MS = 1000;

const OUTCOME: Record<string, string> = {
  started: "opened",
  already_open: "already open",
  missing: "file not found",
  refused: "not allowed",
  failed: "could not start",
};

/**
 * The programs that were open in earlier sessions. You tick what you want back and press Restore: the monitor starts
 * those programs and puts their windows where they were. Programs that are already open are skipped.
 */
export function Workspace({ token, onAuthError }: Props) {
  const [view, setView] = useState<WorkspaceView | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [sessionId, setSessionId] = useState<string | null>(null);
  const [picked, setPicked] = useState<Set<number>>(new Set());
  const [asking, setAsking] = useState(false);
  const [restore, setRestore] = useState<RestoreStatus | null>(null);

  const load = useCallback(async () => {
    try {
      const v = await getJson<WorkspaceView>("/api/v1/local/workspace", token);
      setView(v);
      setSessionId((old) => (old && v.sessions.some((s) => s.id === old) ? old : v.default_id));
      setProblem(null);
    } catch (e) {
      if (e instanceof AuthError) onAuthError();
      else setProblem(`Cannot read the saved sessions: ${(e as Error).message}`);
    }
  }, [token, onAuthError]);

  useEffect(() => {
    void load();
  }, [load]);

  const loadRestore = useCallback(async () => {
    try {
      setRestore(await getJson<RestoreStatus>("/api/v1/local/workspace/restore", token));
    } catch (e) {
      if (e instanceof AuthError) onAuthError();
    }
  }, [token, onAuthError]);

  useEffect(() => {
    void loadRestore();
  }, [loadRestore]);

  const running = restore?.running ?? false;
  useEffect(() => {
    if (!running) return;
    const timer = setInterval(() => void loadRestore(), POLL_MS);
    return () => clearInterval(timer);
  }, [running, loadRestore]);

  const session = view?.sessions.find((s) => s.id === sessionId) ?? null;

  // A session was chosen: tick the programs that are not open yet.
  useEffect(() => {
    if (!session) return;
    setPicked(new Set(session.apps.flatMap((a, i) => (a.already_open ? [] : [i]))));
    // only when a different session is chosen
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [session?.id]);

  const start = async () => {
    if (!session) return;
    setAsking(false);
    setProblem(null);
    try {
      setRestore(await postJson<RestoreStatus>("/api/v1/local/workspace/restore", token, { session_id: session.id, apps: [...picked], confirm: true }));
    } catch (e) {
      if (e instanceof AuthError) onAuthError();
      else setProblem(`Could not restore: ${(e as Error).message}`);
      void loadRestore();
    }
  };

  const chosen = session ? session.apps.filter((_, i) => picked.has(i)) : [];
  const toggle = (i: number) =>
    setPicked((old) => {
      const next = new Set(old);
      if (!next.delete(i)) next.add(i);
      return next;
    });

  return (
    <section id="workspace">
      <div className="sectionhead">
        <h2>Last session</h2>
        <Info>
          Every 30 seconds, and when the PC locks, sleeps or shuts down, the monitor saves which of your programs are open and
          where their windows are. Only the program's file path and the window layout are saved: no window titles, web
          addresses or settings of the program. Windows programs and Rust Monitor are never saved. The file stays on this PC.
          Turn it off with <code>"workspace_snapshots": false</code> in settings.json.
        </Info>
      </div>
      {problem && <p role="alert" className="error">{problem}</p>}

      {view && view.sessions.length === 0 && (
        <p className="quietline">
          Nothing saved yet. The monitor saves your open programs when you restart, or when you quit it. It takes a few
          minutes of use first.
        </p>
      )}

      {running && <p className="quietline" role="status">Opening programs and placing their windows...</p>}
      {restore?.report && !running && (
        <div className="report" role="status" aria-label="Last restore">
          <ul>
            {restore.report.results.map((r, i) => (
              <li key={`${r.name}-${i}`}>
                <b>{r.name}</b>: {OUTCOME[r.outcome] ?? r.outcome}
                {r.outcome === "started" && ` · ${r.windows_placed} of ${r.windows_wanted} windows placed`}
                {r.reason && ` (${r.reason})`}
              </li>
            ))}
          </ul>
        </div>
      )}

      {view && session && (
        <>
          <div className="listtools">
            <select
              className="sessionpick"
              aria-label="Choose a session"
              value={session.id}
              onChange={(e) => setSessionId(e.target.value)}
            >
              {view.sessions.map((s) => (
                <option key={s.id} value={s.id}>
                  {when(s.created_unix)} · {plural(s.apps_count, "app")}
                </option>
              ))}
            </select>
            <span className="hint">
              {plural(session.apps_count, "app")} · {plural(session.windows_count, "window")} · {plural(session.monitors, "screen")}
            </span>
          </div>

          <ListBox
            items={session.apps.map((a, i) => ({ ...a, i }))}
            text={(a) => `${a.name} ${a.exe}`}
            ids={(a) => (a.already_open ? [] : [a.i])}
            picked={picked}
            setPicked={setPicked}
            label="programs"
          >
            {(rows) => (
              <table className="plain picklist">
                <tbody>
                  {rows.map((a) => (
                    <tr key={a.i}>
                      <td>
                        <Checkbox
                          aria-label={`Restore ${a.name}`}
                          checked={picked.has(a.i)}
                          disabled={a.already_open}
                          onCheckedChange={() => toggle(a.i)}
                        />
                      </td>
                      <td className="name" title={a.exe}>{a.name}</td>
                      <td className="num-cell">{plural(a.windows, "window")}</td>
                      <td className="num-cell">{a.already_open ? "already open" : ""}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </ListBox>
          <div className="actions">
            <Button type="button" variant="outline" size="sm" disabled={running || chosen.length === 0} onClick={() => setAsking(true)}
              aria-label={`Restore ${chosen.length} programs`}>
              <Icon name="restore" />Restore {chosen.length}
            </Button>
          </div>
          <AlertDialog open={asking} onOpenChange={setAsking}>
            <AlertDialogContent>
              <AlertDialogHeader>
                <AlertDialogTitle>Open these programs?</AlertDialogTitle>
                <AlertDialogDescription>
                  {`${chosen.map((a) => a.name).join(", ")}. They open with their windows where they were. Programs that are already open are skipped.`}
                </AlertDialogDescription>
              </AlertDialogHeader>
              <AlertDialogFooter>
                <AlertDialogCancel>Cancel</AlertDialogCancel>
                <AlertDialogAction onClick={() => void start()} aria-label="Yes, open them">Yes</AlertDialogAction>
              </AlertDialogFooter>
            </AlertDialogContent>
          </AlertDialog>
        </>
      )}
    </section>
  );
}
