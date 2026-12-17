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

function fakeServer(statuses: object[], startAnswer?: () => Response) {
  posts = 0;
  let get = 0;
  vi.stubGlobal("fetch", async (url: string, init?: RequestInit) => {
    if (url === "/api/v1/hosts") return Response.json([host]);
    if (url === "/api/v1/alerts") return Response.json([]);
    if (url === "/api/v1/hosts/local") return Response.json(report);
    if (url === "/api/v1/hosts/local/history") return Response.json([]);
    if (url === "/api/v1/local/info") return Response.json({ startup: false, disk: true, clean: true });
    if (url === "/api/v1/local/update") return new Response("", { status: 404 });
    if (url === "/api/v1/local/clean" && !init?.method) return Response.json(statuses[Math.min(get++, statuses.length - 1)]);
    if (url === "/api/v1/local/clean/scan") {
      posts++;
      return startAnswer ? startAnswer() : Response.json({ running: true, items_seen: 0, result: null }, { status: 202 });
    }
    return new Response("", { status: 404 });
  });
}

async function openCleanTab() {
  const view = render(<App initialToken="good" />);
  await waitFor(() => expect(screen.getByRole("button", { name: "Clean" })).toBeTruthy());
  fireEvent.click(screen.getByRole("button", { name: "Clean" }));
  return view;
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("Clean tab (scan only)", () => {
  it("says that the scan deletes nothing and that nothing was scanned yet", async () => {
    fakeServer([idle]);
    await openCleanTab();
    await waitFor(() => expect(screen.getByText(/No scan yet/)).toBeTruthy());
    expect(screen.getByText(/it deletes nothing/)).toBeTruthy();
    expect(screen.getByText(/does not make your PC faster/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: /^Delete/ })).toBeNull(); // no delete button in this step
  });

  it("starts a scan only when you press the button, then lists sizes", async () => {
    fakeServer([idle, { running: true, items_seen: 5000, result: null }, { running: false, items_seen: 0, result: result() }]);
    await openCleanTab();
    await waitFor(() => expect(screen.getByText(/No scan yet/)).toBeTruthy());
    expect(posts).toBe(0);
    fireEvent.click(screen.getByRole("button", { name: "Scan for files I can delete" }));
    await waitFor(() => expect(screen.getByText("Temp files")).toBeTruthy(), { timeout: 5000 });
    expect(posts).toBe(1);
    expect(screen.getByText("4.0 GB")).toBeTruthy();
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
    await waitFor(() => expect(screen.getByText(/No scan yet/)).toBeTruthy());
    fireEvent.click(screen.getByRole("button", { name: "Scan for files I can delete" }));
    await waitFor(() => expect(screen.getByRole("alert").textContent).toMatch(/Could not start the scan: a scan is already running/));
  });
});
