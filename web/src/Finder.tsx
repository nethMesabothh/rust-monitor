import { useCallback, useEffect, useState, type ReactNode } from "react";
import { AuthError, getJson, postJson, type FinderStatus, type FileItem } from "./api";
import { Icon, Info } from "./Icon";
import { ListBox } from "./PickList";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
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
  const [tab, setTab] = useState("");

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
    setTab("");
    // only when a different search result arrives
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [scanId]);

  const refresh = () => getJson<FinderStatus>("/api/v1/local/finder", token).then(setStatus).catch(() => undefined);

  const start = async (duplicates = false) => {
    setProblem(null);
    try {
      setStatus(await postJson<FinderStatus>("/api/v1/local/finder/scan", token, { duplicates }));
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
  const groups = result?.duplicates ?? [];
  const copies = groups.flatMap((g) => g.files.map((f) => ({ ...f, bytes: g.bytes })));
  const chosenFolders = folders.filter((d) => picked.has(d.id));
  const chosenFiles = [...files, ...copies].filter((f) => picked.has(f.id));
  const chosenBytes = [...chosenFolders, ...chosenFiles].reduce((sum, d) => sum + d.bytes, 0);
  const nothingPicked = chosenFolders.length + chosenFiles.length === 0;
  const report = status?.report ?? null;
  const docker = result?.docker ?? null;
  const big = files.filter((f) => f.kind === "big");
  const downloads = files.filter((f) => f.kind === "download");
  const dockerHas = !!docker && (docker.disk_files.length > 0 || docker.usage.length > 0);
  const sum = (list: { bytes: number }[]) => bytes(list.reduce((t, x) => t + x.bytes, 0));
  const tabs = [
    ...(folders.length > 0 ? [{ value: "folders", label: "Folders", icon: "folder", size: sum(folders) }] : []),
    ...(big.length > 0 ? [{ value: "big", label: "Big files", icon: "file", size: sum(big) }] : []),
    ...(downloads.length > 0 ? [{ value: "downloads", label: "Old downloads", icon: "download", size: sum(downloads) }] : []),
    ...(groups.length > 0 ? [{ value: "copies", label: "Copies", icon: "copy", size: bytes(groups.reduce((t, g) => t + g.bytes * (g.files.length - 1), 0)) }] : []),
    ...(dockerHas ? [{ value: "docker", label: "Docker", icon: "box", size: docker!.disk_files.length > 0 ? sum(docker!.disk_files) : "" }] : []),
  ];
  const tabInfo: Record<string, ReactNode> = {
    folders: <>Left alone for {TICK_AFTER_DAYS}+ days are ticked. Your project files are never touched.</>,
    downloads: <>Files in Downloads not changed for 90+ days.</>,
    copies: <>Files with exactly the same content in Downloads, Documents, Desktop, Pictures, Videos and Music (5 MB and up). The oldest copy is kept: one copy always stays. "All" ticks every copy except the oldest. Nothing is ticked for you.</>,
    docker: <>Only shown, never cleaned here. Cleaning inside Docker (<code>docker image prune</code>, <code>docker builder prune</code>)
                    frees space inside its disk file, but the file stays big on your drive. To get the space back: quit Docker
                    Desktop, run <code>wsl --shutdown</code>, then shrink the file (search "shrink docker_data.vhdx").</>,
    big: <>Files of 100 MB and up in your user folder (not in AppData, .git or other program folders). They go to the Recycle Bin. Nothing is ticked for you.</>,
  };
  const activeTab = tabs.some((t) => t.value === tab) ? tab : (tabs[0]?.value ?? "");
  const empty = result && folders.length === 0 && files.length === 0 && groups.length === 0;

  const setAll = (next: Set<number>) => setPicked(next);
  const fileList = (list: FileItem[], label: string) => (
    <ListBox items={list} text={(f) => f.path} ids={(f) => [f.id]} picked={picked} setPicked={setAll} disabled={running} label={label}>
      {(rows) => (
        <table className="plain picklist">
          <tbody>
            {rows.map((f) => (
              <tr key={f.id}>
                <td>
                  <Checkbox aria-label={`Move ${f.path} to the Recycle Bin`} checked={picked.has(f.id)}
                    disabled={running} onCheckedChange={() => toggle(f.id)} />
                </td>
                <td className="name" title={f.path}>{f.name}</td>
                <td className="num-cell">{bytes(f.bytes)}</td>
                <td className="num-cell">{unusedFor(f.unused_days)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </ListBox>
  );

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
        <Button type="button" variant="outline" size="sm" disabled={running} onClick={() => void start()} aria-label="Look for big things">
          <Icon name="search" />Look
        </Button>
        <Button type="button" variant="outline" size="sm" disabled={running} onClick={() => void start(true)} aria-label="Look for copies of the same file">
          <Icon name="copy" />Find copies
        </Button>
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

          {tabs.length > 0 && (
            <Tabs value={activeTab} onValueChange={setTab} className="finder-tabs">
              <div className="tabrow">
                <TabsList variant="line" className="tabbar justify-start gap-5 rounded-none p-0" aria-label="What was found">
                  {tabs.map((t) => (
                    <TabsTrigger key={t.value} value={t.value}>
                      <Icon name={t.icon} />{t.label}<span className="tabsize">{t.size}</span>
                    </TabsTrigger>
                  ))}
                </TabsList>
                <Info>{tabInfo[activeTab]}</Info>
              </div>

              <TabsContent value="folders">
                <ListBox items={folders} text={(d) => `${d.project} ${d.path}`} ids={(d) => [d.id]} picked={picked} setPicked={setAll} disabled={running} label="project folders">
                {(rows) => (
                  <table className="plain picklist devlist">
                    <tbody>
                      {rows.map((d) => (
                        <tr key={d.id}>
                          <td>
                            <Checkbox aria-label={`Delete ${d.path}`} checked={picked.has(d.id)}
                    disabled={running} onCheckedChange={() => toggle(d.id)} />
                          </td>
                          <td className="name" title={d.path}>{d.project} <span className="hint">{KIND[d.kind] ?? d.kind}</span></td>
                          <td className="num-cell">{bytes(d.bytes)}</td>
                          <td className="num-cell">{unusedFor(d.unused_days)}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                )}
              </ListBox>
              </TabsContent>

              <TabsContent value="big">
                {fileList(big, "big files")}
              </TabsContent>

              <TabsContent value="downloads">
                {fileList(downloads, "old downloads")}
              </TabsContent>

              <TabsContent value="copies">
                <ListBox items={groups} text={(g) => g.files.map((f) => f.path).join(" ")} ids={(g) => g.files.slice(1).map((f) => f.id)}
                picked={picked} setPicked={setAll} disabled={running} label="copies">
                {(rows) => rows.map((g) => {
                  const ticked = g.files.filter((f) => picked.has(f.id)).length;
                  return (
                    <table className="plain picklist" key={g.files[0].id} aria-label={`${g.files.length} copies of ${g.files[0].name}`}>
                      <tbody>
                        {g.files.map((f, i) => (
                          <tr key={f.id}>
                            <td>
                              <Checkbox aria-label={`Move ${f.path} to the Recycle Bin`} checked={picked.has(f.id)}
                    disabled={running || (!picked.has(f.id) && ticked >= g.files.length - 1)} onCheckedChange={() => toggle(f.id)} />
                            </td>
                            <td className="name" title={f.path}>{f.name} <span className="hint">{i === 0 ? "oldest" : ""} {f.path.replace(/[\\/][^\\/]*$/, "")}</span></td>
                            <td className="num-cell">{bytes(g.bytes)}</td>
                            <td className="num-cell">{unusedFor(f.unused_days)}</td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  );
                })}
              </ListBox>
              </TabsContent>

              <TabsContent value="docker">
                {docker && docker.disk_files.length > 0 && <p className="quietline">Disk file {bytes(docker.disk_files.reduce((s, f) => s + f.bytes, 0))}</p>}
                <table className="plain dockerlist">
                              <thead><tr><th>Inside Docker</th><th>Size</th><th>Could be cleaned</th></tr></thead>
                              <tbody>
                                {(docker?.usage ?? []).map((u) => (
                                  <tr key={u.type}><td>{u.type}</td><td className="num-cell">{u.size}</td><td className="num-cell">{u.reclaimable}</td></tr>
                                ))}
                              </tbody>
                            </table>
              </TabsContent>
            </Tabs>
          )}

          {result.duplicates_scanned && groups.length === 0 && <p className="quietline">No copies of the same file found.</p>}

          {!empty && activeTab !== "docker" && (
            <div className="actions">
              <Button type="button" variant="outline" size="sm" disabled={running || nothingPicked} onClick={() => setAsking(true)}
                aria-label={`Delete selected (${bytes(chosenBytes)})`}>
                <Icon name="trash" />Delete {bytes(chosenBytes)}
              </Button>
            </div>
          )}
          <AlertDialog open={asking} onOpenChange={setAsking}>
            <AlertDialogContent>
              <AlertDialogHeader>
                <AlertDialogTitle>Delete these?</AlertDialogTitle>
                <AlertDialogDescription>
                  {chosenFolders.length > 0 && `Delete ${chosenFolders.length} folder(s) for good`}
                  {chosenFolders.length > 0 && chosenFiles.length > 0 && " and "}
                  {chosenFiles.length > 0 && `${chosenFolders.length > 0 ? "move" : "Move"} ${chosenFiles.length} file(s) to the Recycle Bin`}
                  {" "}({bytes(chosenBytes)})?
                </AlertDialogDescription>
              </AlertDialogHeader>
              <AlertDialogFooter>
                <AlertDialogCancel>Cancel</AlertDialogCancel>
                <AlertDialogAction onClick={() => void remove()} aria-label="Yes, delete these">Yes</AlertDialogAction>
              </AlertDialogFooter>
            </AlertDialogContent>
          </AlertDialog>

        </>
      )}
      {!result && !running && <p className="quietline">Nothing searched yet.</p>}
    </section>
  );
}
