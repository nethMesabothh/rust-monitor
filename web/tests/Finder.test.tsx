import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "../src/App";
import { unusedFor } from "../src/Finder";

const host = {
  agent_id: "local", hostname: "PC", os: "Windows 11", cpu_percent: 1, mem_percent: 1, disk_percent: 1,
  last_seen_secs: 1, status: "ok", alerts: [],
};
const report = {
  info: { hostname: "PC", os_name: "Windows", os_version: "11", kernel_version: "1", cpu_arch: "x86_64", uptime_secs: 5 },
  metrics: {
    cpu_percent: 1, logical_cores: 4, mem_used: 1, mem_total: 2, disk_used: 1, disk_total: 2, net_rx_per_sec: 0, net_tx_per_sec: 0,
    top_processes: [], top_memory: [], drives: [],
  },
};
const item = (id: number, project: string, bytes: number, days: number, kind = "node_modules") => ({
  id, kind, project, path: `C:\\Users\\me\\${project}\\${kind === "node_modules" ? "node_modules" : "target"}`, bytes, files: 10, unused_days: days,
});
const result = (over: object = {}) => ({
  scan_id: "scan-1", finished_unix: 1_700_000_000, seconds: 2, stopped_early: false,
  dev: [item(0, "oldapp", 3 * 1024 ** 3, 200), item(1, "busy", 1024 ** 3, 2, "rust_target")],
  docker: {
    disk_files: [{ path: "C:\\Users\\me\\AppData\\Local\\Docker\\wsl\\disk\\docker_data.vhdx", bytes: 20 * 1024 ** 3 }],
    usage: [{ type: "Images", total: "10", active: "2", size: "5GB", reclaimable: "4GB (80%)" }],
  },
  ...over,
});
const idle = { running: false, items_seen: 0, result: null, report: null };

let deletes: unknown[];
let scans: number;

function fakeServer(statuses: object[]) {
  deletes = [];
  scans = 0;
  let get = 0;
  vi.stubGlobal("fetch", async (url: string, init?: RequestInit) => {
    if (url === "/api/v1/hosts") return Response.json([host]);
    if (url === "/api/v1/alerts") return Response.json([]);
    if (url === "/api/v1/hosts/local") return Response.json(report);
    if (url === "/api/v1/hosts/local/history") return Response.json([]);
    if (url === "/api/v1/local/info") return Response.json({ startup: false, disk: true, clean: false, finder: true });
    if (url === "/api/v1/local/update") return new Response("", { status: 404 });
    if (url === "/api/v1/local/disk") return Response.json({ running: false, root: null, entries_seen: 0, result: null });
    if (url === "/api/v1/local/finder" && !init?.method) return Response.json(statuses[Math.min(get++, statuses.length - 1)]);
    if (url === "/api/v1/local/finder/scan") {
      scans++;
      return Response.json({ ...idle, running: true }, { status: 202 });
    }
    if (url === "/api/v1/local/finder/delete") {
      deletes.push(JSON.parse(String(init?.body)));
      return Response.json({ ...idle, running: true, deleting: true }, { status: 202 });
    }
    return new Response("", { status: 404 });
  });
}

async function openDisk() {
  render(<App initialToken="good" />);
  await waitFor(() => expect(screen.getByRole("button", { name: "Disk" })).toBeTruthy());
  fireEvent.click(screen.getByRole("button", { name: "Disk" }));
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("Finder", () => {
  it("says how long a project was left alone in plain words", () => {
    expect(unusedFor(0)).toBe("today");
    expect(unusedFor(1)).toBe("1 day");
    expect(unusedFor(20)).toBe("20 days");
    expect(unusedFor(200)).toBe("7 months");
    expect(unusedFor(900)).toBe("2 years");
  });

  it("starts a search from the Disk page", async () => {
    fakeServer([idle]);
    await openDisk();
    await screen.findByText("Nothing searched yet. Press the button above.");
    fireEvent.click(screen.getByRole("button", { name: "Look for big folders" }));
    await waitFor(() => expect(scans).toBe(1));
  });

  it("ticks only projects left alone for a long time, and shows Docker without a clean button", async () => {
    fakeServer([{ ...idle, result: result() }]);
    await openDisk();
    const old = (await screen.findByLabelText(/Delete .*oldapp/)) as HTMLInputElement;
    const busy = screen.getByLabelText(/Delete .*busy/) as HTMLInputElement;
    await waitFor(() => expect(old.checked).toBe(true));
    expect(busy.checked).toBe(false);
    expect(screen.getByText(/Docker's disk file is/)).toBeTruthy();
    expect(screen.getByText("4GB (80%)")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /prune/i })).toBeNull();
  });

  it("asks first, then sends ids (never paths) with the scan id", async () => {
    fakeServer([{ ...idle, result: result() }]);
    await openDisk();
    await waitFor(() => expect((screen.getByLabelText(/Delete .*oldapp/) as HTMLInputElement).checked).toBe(true));
    fireEvent.click(screen.getByRole("button", { name: /Delete selected folders/ }));
    expect(deletes.length).toBe(0);
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(deletes.length).toBe(0);
    fireEvent.click(screen.getByRole("button", { name: /Delete selected folders/ }));
    fireEvent.click(screen.getByRole("button", { name: "Yes, delete these folders" }));
    await waitFor(() => expect(deletes.length).toBe(1));
    expect(deletes[0]).toEqual({ scan_id: "scan-1", ids: [0], confirm: true });
  });

  it("shows what was deleted", async () => {
    fakeServer([
      {
        ...idle,
        result: result({ dev: [] }),
        report: { finished_unix: 1, seconds: 3, items: [{ path: "x", freed_bytes: 3 * 1024 ** 3, skipped_files: 0, removed: true }], freed_bytes: 3 * 1024 ** 3, skipped_files: 2, refused: [], stopped_early: false },
      },
    ]);
    await openDisk();
    await screen.findByText(/Deleted 3\.0 GB/);
    expect(screen.getByText(/2 file\(s\) were skipped/)).toBeTruthy();
    expect(screen.getByText(/No big node_modules/)).toBeTruthy();
  });
});
