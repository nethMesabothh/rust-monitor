import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "../src/App";
import { isOn } from "./helpers";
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
  files: [
    { id: 2, kind: "big", name: "movie.mkv", path: "C:\\Users\\me\\Videos\\movie.mkv", bytes: 4 * 1024 ** 3, unused_days: 30 },
    { id: 3, kind: "download", name: "setup.iso", path: "C:\\Users\\me\\Downloads\\setup.iso", bytes: 2 * 1024 ** 3, unused_days: 400 },
  ],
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

/** Radix tabs switch on mouse-down. */
function openTab(name: RegExp | string) {
  fireEvent.mouseDown(screen.getByRole("tab", { name }), { button: 0, ctrlKey: false });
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
    await screen.findByText("Nothing searched yet.");
    fireEvent.click(screen.getByRole("button", { name: "Look for big things" }));
    await waitFor(() => expect(scans).toBe(1));
  });

  it("ticks only projects left alone for a long time, and shows Docker without a clean button", async () => {
    fakeServer([{ ...idle, result: result() }]);
    await openDisk();
    const old = (await screen.findByLabelText(/Delete .*oldapp/)) as HTMLButtonElement;
    const busy = screen.getByLabelText(/Delete .*busy/) as HTMLButtonElement;
    await waitFor(() => expect(isOn(old)).toBe(true));
    expect(isOn(busy)).toBe(false);
    openTab(/Docker/);
    expect(await screen.findByText(/Disk file 20\.0 GB/)).toBeTruthy();
    expect(screen.getByText("4GB (80%)")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /prune/i })).toBeNull();
  });

  it("asks first, then sends ids (never paths) with the scan id", async () => {
    fakeServer([{ ...idle, result: result() }]);
    await openDisk();
    await waitFor(() => expect(isOn(screen.getByLabelText(/Delete .*oldapp/))).toBe(true));
    fireEvent.click(screen.getByRole("button", { name: /Delete selected/ }));
    expect(deletes.length).toBe(0);
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(deletes.length).toBe(0);
    fireEvent.click(screen.getByRole("button", { name: /Delete selected/ }));
    fireEvent.click(screen.getByRole("button", { name: "Yes, delete these" }));
    await waitFor(() => expect(deletes.length).toBe(1));
    expect(deletes[0]).toEqual({ scan_id: "scan-1", ids: [0], confirm: true });
  });

  it("shows what was deleted", async () => {
    fakeServer([
      {
        ...idle,
        result: result({ dev: [], files: [] }),
        report: { finished_unix: 1, seconds: 3, items: [{ path: "x", freed_bytes: 3 * 1024 ** 3, skipped_files: 0, removed: true }], freed_bytes: 3 * 1024 ** 3, skipped_files: 2, refused: [], stopped_early: false },
      },
    ]);
    await openDisk();
    await screen.findByText(/Freed 3\.0 GB/);
    expect(screen.getByText(/2 skipped/)).toBeTruthy();
    expect(screen.getByText(/Nothing big found/)).toBeTruthy();
  });

  it("never ticks files for you, and files go to the Recycle Bin (asked first, ids only)", async () => {
    fakeServer([{ ...idle, result: result() }]);
    await openDisk();
    await screen.findByLabelText(/Delete .*oldapp/);
    openTab(/Big files/);
    const movie = (await screen.findByLabelText(/Move .*movie\.mkv to the Recycle Bin/)) as HTMLButtonElement;
    expect(isOn(movie)).toBe(false);
    openTab(/Old downloads/);
    const iso = (await screen.findByLabelText(/Move .*setup\.iso/)) as HTMLButtonElement;
    expect(isOn(iso)).toBe(false);
    fireEvent.click(iso);
    fireEvent.click(screen.getByRole("button", { name: /Delete selected/ }));
    expect(screen.getByText(/Delete 1 folder\(s\) for good and move 1 file\(s\) to the Recycle Bin/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Yes, delete these" }));
    await waitFor(() => expect(deletes.length).toBe(1));
    expect(deletes[0]).toEqual({ scan_id: "scan-1", ids: [0, 3], confirm: true });
  });

  it("keeps long explanations behind a question mark", async () => {
    fakeServer([{ ...idle, result: result() }]);
    await openDisk();
    await screen.findByLabelText(/Delete .*oldapp/);
    expect(screen.queryByText(/Files go to the Recycle Bin/)).toBeNull();
    fireEvent.click(screen.getAllByRole("button", { name: "More info" })[0]);
    expect(screen.getByText(/Files go to the Recycle Bin/)).toBeTruthy();
  });

  it("lists copies, ticks the extras (not the oldest), and never lets you tick every copy of a file", async () => {
    const dups = [{ bytes: 8 * 1024 ** 2, files: [4, 5, 6].map((id, i) => ({ id, name: "photo.jpg", path: `C:\\Users\\me\\Pictures\\c${i}\\photo.jpg`, unused_days: 300 - i })) }];
    fakeServer([{ ...idle, result: result({ dev: [], files: [], duplicates: dups, duplicates_scanned: true }) }]);
    await openDisk();
    await screen.findByLabelText("Select all copies");
    const boxes = () => screen.getAllByLabelText(/Move .*photo\.jpg/) as HTMLButtonElement[];
    expect(boxes().some((b) => isOn(b))).toBe(false);
    fireEvent.click(screen.getByLabelText("Select all copies"));
    expect(boxes().map((b) => isOn(b))).toEqual([false, true, true]);
    expect(boxes()[0].disabled).toBe(true); // the last copy cannot be ticked
    fireEvent.click(screen.getByRole("button", { name: /Delete selected/ }));
    fireEvent.click(screen.getByRole("button", { name: "Yes, delete these" }));
    await waitFor(() => expect(deletes.length).toBe(1));
    expect(deletes[0]).toEqual({ scan_id: "scan-1", ids: [5, 6], confirm: true });
  });

  it("has select all and a search box on a long list, and the list scrolls inside its own box", async () => {
    const many = Array.from({ length: 14 }, (_, i) => ({
      id: 10 + i, kind: "big", name: `video${i}.mkv`, path: `C:\\Users\\me\\Videos\\${i % 2 ? "trips" : "work"}\\video${i}.mkv`, bytes: (200 + i) * 1024 ** 2, unused_days: 5,
    }));
    fakeServer([{ ...idle, result: result({ dev: [], files: many }) }]);
    await openDisk();
    await screen.findByLabelText(/Move .*video0\.mkv/);
    expect(document.querySelector(".scrollbox")).toBeTruthy();
    // search narrows the list, and select all ticks only what the search shows
    fireEvent.change(screen.getByLabelText("Search big files"), { target: { value: "trips" } });
    expect(screen.getAllByLabelText(/Move /).length).toBe(7);
    expect(screen.getByText("7 of 14")).toBeTruthy();
    fireEvent.click(screen.getByLabelText("Select all big files"));
    expect((screen.getAllByLabelText(/Move /) as HTMLButtonElement[]).every((b) => isOn(b))).toBe(true);
    fireEvent.change(screen.getByLabelText("Search big files"), { target: { value: "" } });
    expect((screen.getAllByLabelText(/Move /) as HTMLButtonElement[]).filter((b) => isOn(b)).length).toBe(7);
    // a second press clears them
    fireEvent.click(screen.getByLabelText("Select all big files"));
    fireEvent.click(screen.getByLabelText("Select all big files"));
    expect((screen.getAllByLabelText(/Move /) as HTMLButtonElement[]).filter((b) => isOn(b)).length).toBe(0);
    fireEvent.change(screen.getByLabelText("Search big files"), { target: { value: "zzz" } });
    expect(screen.getByText("Nothing matches.")).toBeTruthy();
  });

  it("opens the ? only on click, not on hover", async () => {
    fakeServer([{ ...idle, result: result() }]);
    await openDisk();
    const q = (await screen.findAllByRole("button", { name: "More info" }))[0];
    fireEvent.mouseEnter(q);
    fireEvent.mouseOver(q);
    expect(screen.queryByRole("dialog")).toBeNull();
    fireEvent.click(q);
    expect(await screen.findByRole("dialog")).toBeTruthy();
  });
});
