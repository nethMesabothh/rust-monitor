// Shapes of the JSON the Rust server sends. Keep in sync with src/server.rs and src/history.rs.

export type Status = "ok" | "alert" | "offline";

export interface Alert {
  kind: "cpu" | "memory" | "disk" | "offline";
  message: string;
  since_secs: number;
}

export interface HostSummary {
  agent_id: string;
  hostname: string;
  os: string;
  cpu_percent: number;
  mem_percent: number;
  disk_percent: number;
  last_seen_secs: number;
  status: Status;
  alerts: Alert[];
}

export interface AlertRow extends Alert {
  agent_id: string;
  hostname: string;
}

export interface DriveInfo {
  name: string;
  used: number;
  total: number;
}

export interface ProcessInfo {
  pid: number;
  name: string;
  cpu_percent: number;
  memory: number;
  /** How many copies of the program run (older servers may not send it). */
  count?: number;
}

export interface Report {
  info: {
    hostname: string;
    os_name: string;
    os_version: string;
    kernel_version: string;
    cpu_arch: string;
    uptime_secs: number;
  };
  metrics: {
    cpu_percent: number;
    logical_cores: number;
    mem_used: number;
    mem_total: number;
    disk_used: number;
    disk_total: number;
    net_rx_per_sec: number;
    net_tx_per_sec: number;
    top_processes: ProcessInfo[];
    /** Absent when the agent is older than this feature. */
    top_memory?: ProcessInfo[];
    /** Each drive on its own. Absent when the agent is older than this feature. */
    drives?: DriveInfo[];
  };
}

/** One chart point. Same short names as the server's `Sample`. */
export interface Sample {
  t: number;
  cpu: number;
  mem: number;
  disk: number;
  rx: number;
  tx: number;
}

export class AuthError extends Error {
  constructor() {
    super("Wrong or expired viewer token.");
  }
}

/** GET a path with the viewer token. 401 becomes an AuthError so the app can ask again. */
export async function getJson<T>(path: string, token: string): Promise<T> {
  const res = await fetch(path, { headers: { Authorization: `Bearer ${token}` } });
  if (res.status === 401) throw new AuthError();
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  return (await res.json()) as T;
}

/** Which personal-mode tools this server offers (the call is a 404 in multi-machine mode). */
export interface LocalInfo {
  startup: boolean;
  disk: boolean;
  /** The clean-up helper (older servers do not send it). */
  clean?: boolean;
  /** The finder for big folders and Docker (older servers do not send it). */
  finder?: boolean;
  /** Workspace memory is on (older servers do not send it). */
  workspace?: boolean;
}

export interface RestoreStatus {
  running: boolean;
  report: {
    finished_unix: number;
    seconds: number;
    results: {
      name: string;
      outcome: "started" | "already_open" | "missing" | "refused" | "failed";
      reason: string | null;
      windows_wanted: number;
      windows_placed: number;
    }[];
  } | null;
}

export interface WorkspaceView {
  default_id: string | null;
  sessions: {
    id: string;
    created_unix: number;
    reason: string;
    monitors: number;
    apps_count: number;
    windows_count: number;
    apps: { name: string; exe: string; windows: number; already_open: boolean }[];
  }[];
}

export interface SizeEntry {
  path: string;
  bytes: number;
}

export interface ScanResult {
  root: string;
  finished_unix: number;
  seconds: number;
  total_bytes: number;
  entries_seen: number;
  skipped: number;
  /** Why the scan stopped before the end (the numbers are then only part of the picture). */
  stopped_early: string | null;
  folders: SizeEntry[];
  files: SizeEntry[];
}

export interface DiskStatus {
  running: boolean;
  root: "home" | "system" | null;
  entries_seen: number;
  result: ScanResult | null;
}

export interface StartupEntry {
  id: string;
  name: string;
  command: string;
  source: string;
  enabled: boolean;
  can_toggle: boolean;
  note: string | null;
}

export interface StartupList {
  supported: boolean;
  entries: StartupEntry[];
}

/** POST JSON with the viewer token. The server's `{"error": "..."}` text becomes the Error message. */
export async function postJson<T>(path: string, token: string, body: unknown): Promise<T> {
  const res = await fetch(path, {
    method: "POST",
    headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  if (res.status === 401) throw new AuthError();
  if (!res.ok) {
    let text = `The server answered ${res.status}.`;
    try {
      const j = (await res.json()) as { error?: string };
      if (j.error) text = j.error;
    } catch {
      // keep the generic text
    }
    throw new Error(text);
  }
  if (res.status === 204) return undefined as T; // nothing to read
  return (await res.json()) as T;
}

export interface CleanCategory {
  id: string;
  title: string;
  note: string;
  default_on: boolean;
  files: number;
  bytes: number;
  found: boolean;
}

export interface DeletedItem {
  id: string;
  title: string;
  deleted_files: number;
  freed_bytes: number;
  skipped_files: number;
}

export interface DeleteReport {
  finished_unix: number;
  seconds: number;
  items: DeletedItem[];
  freed_bytes: number;
  deleted_files: number;
  skipped_files: number;
  refused: string[];
  stopped_early: boolean;
}

export interface CleanStatus {
  running: boolean;
  /** True while the running job is a delete. */
  deleting?: boolean;
  report?: DeleteReport | null;
  items_seen: number;
  result: {
    finished_unix: number;
    seconds: number;
    categories: CleanCategory[];
    total_bytes: number;
    stopped_early: boolean;
  } | null;
}

export interface DevItem {
  id: number;
  kind: "node_modules" | "rust_target";
  project: string;
  path: string;
  bytes: number;
  files: number;
  unused_days: number;
}

export interface FileItem {
  id: number;
  kind: "big" | "download";
  name: string;
  path: string;
  bytes: number;
  unused_days: number;
}

export interface FinderStatus {
  running: boolean;
  deleting?: boolean;
  items_seen: number;
  report?: {
    finished_unix: number;
    seconds: number;
    items: { path: string; freed_bytes: number; skipped_files: number; removed: boolean; recycled: boolean }[];
    freed_bytes: number;
    skipped_files: number;
    refused: string[];
    stopped_early: boolean;
  } | null;
  result: {
    scan_id: string;
    finished_unix: number;
    seconds: number;
    stopped_early: boolean;
    dev: DevItem[];
    files: FileItem[];
    duplicates?: { bytes: number; files: { id: number; name: string; path: string; unused_days: number }[] }[];
    duplicates_scanned?: boolean;
    docker: {
      disk_files: { path: string; bytes: number }[];
      usage: { type: string; total: string; active: string; size: string; reclaimable: string }[];
    };
  } | null;
}

/** Is a newer version out? `problem` is quiet: the page shows nothing for it. */
export interface UpdateInfo {
  current: string;
  latest: string | null;
  newer: boolean;
  enabled: boolean;
  problem: string | null;
}

/** What the server answers after a close request (counts of programs). */
export interface CloseOutcome {
  matched: number;
  protected: number;
  asked: number;
  ended: number;
}
