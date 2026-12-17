import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "../src/App";

const host = {
  agent_id: "local", hostname: "PC", os: "Windows 11", cpu_percent: 1, mem_percent: 1, disk_percent: 1,
  last_seen_secs: 1, status: "ok", alerts: [],
};
const drives = [
  { name: "C:\\", used: 900 * 1024 ** 3, total: 1000 * 1024 ** 3 },
  { name: "D:\\", used: 100 * 1024 ** 3, total: 2000 * 1024 ** 3 },
];
const report = {
  info: { hostname: "PC", os_name: "Windows", os_version: "11", kernel_version: "1", cpu_arch: "x86_64", uptime_secs: 5 },
  metrics: {
    cpu_percent: 1, logical_cores: 4, mem_used: 1, mem_total: 2, disk_used: 1, disk_total: 2, net_rx_per_sec: 0, net_tx_per_sec: 0,
    top_processes: [], top_memory: [], drives,
  },
};

const result = (over: Record<string, unknown> = {}) => ({
  root: "C:\\Users\\me", finished_unix: 1_700_000_000, seconds: 12.4, total_bytes: 10 * 1024 ** 3, entries_seen: 123456,
  skipped: 3, stopped_early: null,
  folders: [{ path: "C:\\Users\\me\\AppData", bytes: 6 * 1024 ** 3 }, { path: "C:\\Users\\me\\Downloads", bytes: 2 * 1024 ** 3 }],
  files: [{ path: "C:\\Users\\me\\Downloads\\big.iso", bytes: 1024 ** 3 }],
  ...over,
});

interface Server {
  /** What GET /disk answers, in order; the last one repeats. */
  statuses: object[];
  post?: () => Response;
}

let posts: unknown[];

function fakeServer({ statuses, post }: Server) {
  posts = [];
  let get = 0;
  vi.stubGlobal("fetch", async (url: string, init?: RequestInit) => {
    if (url === "/api/v1/hosts") return Response.json([host]);
    if (url === "/api/v1/alerts") return Response.json([]);
    if (url === "/api/v1/hosts/local") return Response.json(report);
    if (url === "/api/v1/hosts/local/history") return Response.json([]);
    if (url === "/api/v1/local/info") return Response.json({ startup: false, disk: true });
    if (url === "/api/v1/local/disk" && !init?.method) return Response.json(statuses[Math.min(get++, statuses.length - 1)]);
    if (url === "/api/v1/local/disk/scan") {
      posts.push(JSON.parse(String(init?.body)));
      return post ? post() : Response.json({ running: true, root: "home", entries_seen: 0, result: null }, { status: 202 });
    }
    return new Response("", { status: 404 });
  });
}

const idle = { running: false, root: null, entries_seen: 0, result: null };

async function openDiskTab() {
  const view = render(<App initialToken="good" />);
  await waitFor(() => expect(screen.getByRole("button", { name: "Disk" })).toBeTruthy());
  fireEvent.click(screen.getByRole("button", { name: "Disk" }));
  return view;
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("Disk tab", () => {
  it("shows each drive and says that nothing was scanned yet", async () => {
    fakeServer({ statuses: [idle] });
    await openDiskTab();
    await waitFor(() => expect(screen.getByText("C:\\")).toBeTruthy());
    expect(screen.getByText("D:\\")).toBeTruthy();
    expect(screen.getByText("90.0%")).toBeTruthy(); // C: is 900 of 1000
    expect(screen.getByText(/No scan yet/)).toBeTruthy();
    expect(screen.getByText(/never opens, changes or deletes/)).toBeTruthy();
  });

  it("has no way to delete anything", async () => {
    fakeServer({ statuses: [{ running: false, root: null, entries_seen: 0, result: result() }] });
    const { container } = await openDiskTab();
    await waitFor(() => expect(screen.getByText("Biggest files")).toBeTruthy());
    const buttons = [...container.querySelectorAll("#disk button")].map((b) => b.textContent);
    expect(buttons).toEqual(["Scan my user folder", "Scan the whole system drive (slower)"]);
    expect(container.querySelector("#disk a")).toBeNull();
  });

  it("starts a scan, shows progress, then the result", async () => {
    fakeServer({
      statuses: [
        idle,
        { running: true, root: "home", entries_seen: 5000, result: null },
        { running: false, root: null, entries_seen: 0, result: result() },
      ],
    });
    await openDiskTab();
    await waitFor(() => expect(screen.getByText("Scan my user folder")).toBeTruthy());
    fireEvent.click(screen.getByText("Scan my user folder"));
    expect(posts).toEqual([{ root: "home" }]);
    await waitFor(() => expect(screen.getByText(/Scanning the user folder/)).toBeTruthy());
    expect((screen.getByText("Scan my user folder") as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByText(/Scan the whole system drive/) as HTMLButtonElement).disabled).toBe(true);

    await waitFor(() => expect(screen.getByText("C:\\Users\\me\\AppData")).toBeTruthy(), { timeout: 5000 });
    expect(screen.getByText("C:\\Users\\me\\Downloads\\big.iso")).toBeTruthy();
    expect(screen.getByText("6.0 GB")).toBeTruthy();
    expect(screen.getByText(/3 item\(s\) could not be read/)).toBeTruthy();
    expect(screen.getByText(/in 123,456 items, 12 s/)).toBeTruthy();
    expect(screen.queryByText(/Stopped early/)).toBeNull();
    expect((screen.getByText("Scan my user folder") as HTMLButtonElement).disabled).toBe(false);
  });

  it("shows how long a scan took in plain words", async () => {
    const { took } = await import("../src/Disk");
    expect([took(0.4), took(12.4), took(59.6), took(65), took(120)]).toEqual(["0 s", "12 s", "1 min 0 s", "1 min 5 s", "2 min 0 s"]);
  });

  it("warns when a scan stopped before the end", async () => {
    fakeServer({ statuses: [{ running: false, root: null, entries_seen: 0, result: result({ stopped_early: "time limit (120 s)" }) }] });
    await openDiskTab();
    await waitFor(() => expect(screen.getByRole("alert").textContent).toMatch(/Stopped early: time limit \(120 s\).*only part of the disk/));
  });

  it("explains a refused start, for example when a scan is already running", async () => {
    fakeServer({
      statuses: [idle],
      post: () => Response.json({ error: "a scan is already running" }, { status: 409 }),
    });
    await openDiskTab();
    await waitFor(() => expect(screen.getByText("Scan the whole system drive (slower)")).toBeTruthy());
    fireEvent.click(screen.getByText("Scan the whole system drive (slower)"));
    await waitFor(() => expect(screen.getByRole("alert").textContent).toMatch(/Could not start the scan: a scan is already running/));
    expect(posts).toEqual([{ root: "system" }]);
  });

  it("writes hostile file names as plain text", async () => {
    const hostile = '<img src=x onerror="window.__pwned=1">.exe';
    fakeServer({
      statuses: [{ running: false, root: null, entries_seen: 0, result: result({ files: [{ path: hostile, bytes: 5 }], folders: [] }) }],
    });
    const { container } = await openDiskTab();
    await waitFor(() => expect(screen.getByText(hostile)).toBeTruthy());
    expect(container.querySelector("#disk img")).toBeNull();
    expect((window as unknown as { __pwned?: number }).__pwned).toBeUndefined();
  });

  it("lists the drives on a machine's detail view too, and copes with older agents", async () => {
    fakeServer({ statuses: [idle] });
    render(<App initialToken="good" />);
    // personal mode with one PC: its details open by themselves (no list to click)
    await waitFor(() => expect(screen.getByText("Drives")).toBeTruthy());
    expect(screen.queryByText("OK")).toBeNull();
    expect(screen.getByText("C:\\")).toBeTruthy();
    cleanup();

    const old = { ...report, metrics: { ...report.metrics, drives: undefined } };
    vi.stubGlobal("fetch", async (url: string) =>
      url === "/api/v1/hosts" ? Response.json([host])
      : url === "/api/v1/alerts" ? Response.json([])
      : url === "/api/v1/hosts/local" ? Response.json(old)
      : url === "/api/v1/hosts/local/history" ? Response.json([])
      : new Response("", { status: 404 }));
    const { container } = render(<App initialToken="good" />);
    await waitFor(() => expect(screen.getByText("OK")).toBeTruthy());
    fireEvent.click(screen.getByText("OK").closest("tr")!);
    await waitFor(() => expect(screen.getByText("Top programs by CPU")).toBeTruthy());
    expect(screen.queryByText("Drives")).toBeNull();
    expect(container.innerHTML).not.toMatch(/NaN|Infinity|undefined/);
  });
});
