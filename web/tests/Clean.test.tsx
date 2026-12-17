import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "../src/App";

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
const cat = (id: string, title: string, bytes: number, over: object = {}) => ({
  id, title, note: `about ${title}`, default_on: true, files: 3, bytes, found: true, ...over,
});
const result = (over: object = {}) => ({
  finished_unix: 1_700_000_000, seconds: 2, total_bytes: 5 * 1024 ** 3, stopped_early: false,
  categories: [cat("temp", "Temp files", 4 * 1024 ** 3), cat("dev", "Developer download caches", 1024 ** 3, { default_on: false }), cat("recycle", "Recycle Bin", 0, { found: false })],
  ...over,
});
const idle = { running: false, items_seen: 0, result: null };

let posts: number;
let deletes: unknown[];

function fakeServer(statuses: object[], startAnswer?: () => Response, deleteAnswer?: () => Response) {
  posts = 0;
  deletes = [];
  let get = 0;
  vi.stubGlobal("fetch", async (url: string, init?: RequestInit) => {
    if (url === "/api/v1/hosts") return Response.json([host]);
    if (url === "/api/v1/alerts") return Response.json([]);
    if (url === "/api/v1/hosts/local") return Response.json(report);
    if (url === "/api/v1/hosts/local/history") return Response.json([]);
    if (url === "/api/v1/local/info") return Response.json({ startup: false, disk: true, clean: true });
    if (url === "/api/v1/local/update") return new Response("", { status: 404 });
    if (url === "/api/v1/local/disk") return Response.json({ running: false, root: null, entries_seen: 0, result: null });
    if (url === "/api/v1/local/clean" && !init?.method) return Response.json(statuses[Math.min(get++, statuses.length - 1)]);
    if (url === "/api/v1/local/clean/scan") {
      posts++;
      return startAnswer ? startAnswer() : Response.json({ running: true, items_seen: 0, result: null }, { status: 202 });
    }
    if (url === "/api/v1/local/clean/delete") {
      deletes.push(JSON.parse(String(init?.body)));
      return deleteAnswer ? deleteAnswer() : Response.json({ running: true, deleting: true, items_seen: 0, result: null, report: null }, { status: 202 });
    }
    return new Response("", { status: 404 });
  });
}

async function openCleanTab() {
  // "Free up space" lives on the Disk page, between the drives and the "what fills my disk" scan
  const view = render(<App initialToken="good" />);
  await waitFor(() => expect(screen.getByRole("button", { name: "Disk" })).toBeTruthy());
  fireEvent.click(screen.getByRole("button", { name: "Disk" }));
  return view;
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("Disk page: free up space (scan)", () => {
  it("says that the scan deletes nothing and that nothing was scanned yet", async () => {
    fakeServer([idle]);
    await openCleanTab();
    await waitFor(() => expect(screen.getByText(/Nothing measured yet/)).toBeTruthy());
    for (const b of screen.getAllByRole("button", { name: "More info" })) fireEvent.click(b);
    expect(screen.getByText(/The scan only measures/)).toBeTruthy();
    expect(screen.getByText(/does not make your PC faster/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: /^Delete/ })).toBeNull(); // nothing to delete before a scan
  });

  it("starts a scan only when you press the button, then lists sizes", async () => {
    fakeServer([idle, { running: true, items_seen: 5000, result: null }, { running: false, items_seen: 0, result: result() }]);
    await openCleanTab();
    await waitFor(() => expect(screen.getByText(/Nothing measured yet/)).toBeTruthy());
    expect(posts).toBe(0);
    fireEvent.click(screen.getByRole("button", { name: "Scan for files I can delete" }));
    await waitFor(() => expect(screen.getByText("Temp files")).toBeTruthy(), { timeout: 5000 });
    expect(posts).toBe(1);
    expect(screen.getByText("4.0 GB")).toBeTruthy();
    for (const b of screen.getAllByRole("button", { name: "More info" })) fireEvent.click(b);
    expect(screen.getByText("about Developer download caches")).toBeTruthy();
    expect(screen.getByText("not found")).toBeTruthy(); // the Recycle Bin line on a PC without one
    expect(screen.getByText(/5\.0 GB could be deleted in total/)).toBeTruthy();
  });

  it("warns when the scan ran out of time, and shows a refused start", async () => {
    fakeServer([{ running: false, items_seen: 0, result: result({ stopped_early: true }) }]);
    await openCleanTab();
    await waitFor(() => expect(screen.getByRole("alert").textContent).toMatch(/Stopped early.*only part/));
    cleanup();
    fakeServer([idle], () => Response.json({ error: "a scan is already running" }, { status: 409 }));
    await openCleanTab();
    await waitFor(() => expect(screen.getByText(/Nothing measured yet/)).toBeTruthy());
    fireEvent.click(screen.getByRole("button", { name: "Scan for files I can delete" }));
    await waitFor(() => expect(screen.getByRole("alert").textContent).toMatch(/Could not start the scan: a scan is already running/));
  });
});

const deleteReport = (over: object = {}) => ({
  finished_unix: 1_700_000_100, seconds: 3, freed_bytes: 4 * 1024 ** 3, deleted_files: 1200, skipped_files: 7, refused: [],
  stopped_early: false,
  items: [{ id: "temp", title: "Temp files", deleted_files: 1200, freed_bytes: 4 * 1024 ** 3, skipped_files: 7 }],
  ...over,
});
const scanned = { running: false, items_seen: 0, result: result(), report: null };

describe("Disk page: free up space (delete)", () => {
  it("ticks the safe lines by default, leaves browser and developer caches unticked, and shows the total", async () => {
    fakeServer([scanned]);
    await openCleanTab();
    await waitFor(() => expect((screen.getByLabelText("Delete Temp files") as HTMLInputElement).checked).toBe(true));
    expect((screen.getByLabelText("Delete Developer download caches") as HTMLInputElement).checked).toBe(false);
    expect((screen.getByLabelText("Delete Recycle Bin") as HTMLInputElement).disabled).toBe(true); // nothing there
    expect(screen.getByRole("button", { name: "Delete selected files (4.0 GB)" })).toBeTruthy();
    fireEvent.click(screen.getByLabelText("Delete Developer download caches"));
    expect(screen.getByRole("button", { name: "Delete selected files (5.0 GB)" })).toBeTruthy();
  });

  it("asks first: nothing is sent until you confirm, and Cancel sends nothing", async () => {
    fakeServer([scanned]);
    await openCleanTab();
    await waitFor(() => expect((screen.getByLabelText("Delete Temp files") as HTMLInputElement).checked).toBe(true));
    fireEvent.click(screen.getByRole("button", { name: /^Delete selected files/ }));
    expect(screen.getByText(/Delete 4\.0 GB from: Temp files\? This cannot be undone\./)).toBeTruthy();
    expect(deletes).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(deletes).toEqual([]);
    expect(screen.getByRole("button", { name: /^Delete selected files/ })).toBeTruthy();
  });

  it("sends only the ids of the ticked lines, with the confirmation, then shows what was deleted", async () => {
    fakeServer([scanned, { running: true, deleting: true, items_seen: 900, result: null, report: null },
      { running: false, items_seen: 0, result: result({ finished_unix: 1_700_000_200, total_bytes: 1024 ** 3, categories: [cat("temp", "Temp files", 0), cat("dev", "Developer download caches", 1024 ** 3, { default_on: false })] }), report: deleteReport() }]);
    await openCleanTab();
    await waitFor(() => expect((screen.getByLabelText("Delete Temp files") as HTMLInputElement).checked).toBe(true));
    fireEvent.click(screen.getByRole("button", { name: /^Delete selected files/ }));
    fireEvent.click(screen.getByRole("button", { name: "Yes, delete these files" }));
    await waitFor(() => expect(deletes).toEqual([{ ids: ["temp"], confirm: true }]));
    await waitFor(() => expect(screen.getByText(/Deleted 4\.0 GB/)).toBeTruthy(), { timeout: 5000 });
    expect(screen.getByText(/7 file\(s\) were skipped because they are in use or protected/)).toBeTruthy();
    expect(screen.getByText(/1\.0 GB could be deleted in total/)).toBeTruthy(); // measured again
    // nothing left to delete in temp: the line is not ticked or tickable any more
    expect((screen.getByLabelText("Delete Temp files") as HTMLInputElement).disabled).toBe(true);
  });

  it("shows a refused delete and never claims it worked", async () => {
    fakeServer([scanned], undefined, () => Response.json({ error: "a scan or delete is already running" }, { status: 409 }));
    await openCleanTab();
    await waitFor(() => expect((screen.getByLabelText("Delete Temp files") as HTMLInputElement).checked).toBe(true));
    fireEvent.click(screen.getByRole("button", { name: /^Delete selected files/ }));
    fireEvent.click(screen.getByRole("button", { name: "Yes, delete these files" }));
    await waitFor(() => expect(screen.getByRole("alert").textContent).toMatch(/Could not delete: a scan or delete is already running/));
    expect(screen.queryByText(/Deleted /)).toBeNull();
  });

  it("offers nothing to delete when nothing is ticked", async () => {
    fakeServer([scanned]);
    await openCleanTab();
    await waitFor(() => expect((screen.getByLabelText("Delete Temp files") as HTMLInputElement).checked).toBe(true));
    fireEvent.click(screen.getByLabelText("Delete Temp files"));
    expect((screen.getByRole("button", { name: /^Delete selected files/ }) as HTMLButtonElement).disabled).toBe(true);
  });
});
