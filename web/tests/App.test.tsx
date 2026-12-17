import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "../src/App";

const HOSTILE = '<img src=x onerror="window.__pwned=1">';

const host = {
  agent_id: "abc123",
  hostname: HOSTILE,
  os: "Windows 11",
  cpu_percent: 45,
  mem_percent: 50,
  disk_percent: 95,
  last_seen_secs: 1,
  status: "alert",
  alerts: [],
};
const report = {
  info: { hostname: HOSTILE, os_name: "Windows", os_version: "11", kernel_version: "1", cpu_arch: "x86_64", uptime_secs: 93784 },
  metrics: {
    cpu_percent: 45, logical_cores: 8, mem_used: 8 * 1024 ** 3, mem_total: 16 * 1024 ** 3,
    disk_used: 1, disk_total: 2, net_rx_per_sec: 1000, net_tx_per_sec: 10,
    top_processes: [{ pid: 8420, name: "chrome.exe", cpu_percent: 12.4, memory: 1024 ** 3, count: 14 }],
    top_memory: [{ pid: 77, name: "code.exe", cpu_percent: 1, memory: 3 * 1024 ** 3, count: 1 }],
  },
};
const history = [
  { t: 100, cpu: 10, mem: 50, disk: 90, rx: 1, tx: 1 },
  { t: 110, cpu: 20, mem: 50, disk: 90, rx: 2, tx: 2 },
];

let calls: { url: string; auth: string | null }[];

/** A fake server: knows which token is valid and answers the 4 URLs the page uses. */
function fakeServer(validToken: string, reportBody: unknown = report) {
  calls = [];
  vi.stubGlobal("fetch", async (url: string, init?: RequestInit) => {
    const auth = new Headers(init?.headers).get("Authorization");
    calls.push({ url, auth });
    if (auth !== `Bearer ${validToken}`) return new Response("", { status: 401 });
    const body =
      url === "/api/v1/hosts" ? [host]
      : url === "/api/v1/alerts" ? [{ agent_id: "abc123", hostname: HOSTILE, kind: "disk", message: "Disk at 95% (limit 90%)", since_secs: 70 }]
      : url === "/api/v1/hosts/abc123" ? reportBody
      : url === "/api/v1/hosts/abc123/history" ? history
      : null;
    return body === null ? new Response("", { status: 404 }) : Response.json(body);
  });
}

beforeEach(() => {
  (window as unknown as { __pwned?: number }).__pwned = undefined;
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("App", () => {
  it("starts logged out and asks for the token", () => {
    fakeServer("good");
    render(<App />);
    expect(screen.getByLabelText("Viewer token")).toBeTruthy();
    expect(calls).toHaveLength(0);
  });

  it("logs in with a token, shows machines and alerts, and sends the token only as a header", async () => {
    fakeServer("good");
    render(<App />);
    fireEvent.change(screen.getByLabelText("Viewer token"), { target: { value: "good" } });
    fireEvent.click(screen.getByText("Connect"));

    await waitFor(() => expect(screen.getByText("ALERT")).toBeTruthy());
    expect(screen.getByText("95.0%")).toBeTruthy(); // disk meter
    expect(screen.getByText(/Disk at 95%/)).toBeTruthy();
    expect(calls.every((c) => c.auth === "Bearer good" && !c.url.includes("good"))).toBe(true);
  });

  it("shows a hostile hostname as plain text and never as HTML", async () => {
    fakeServer("good");
    const { container } = render(<App initialToken="good" />);
    await waitFor(() => expect(container.textContent).toContain(HOSTILE));
    expect(container.querySelector("img")).toBeNull();
    expect((window as unknown as { __pwned?: number }).__pwned).toBeUndefined();
  });

  it("logs in by itself when it starts with a token from the link", async () => {
    fakeServer("good");
    render(<App initialToken="good" />);
    await waitFor(() => expect(screen.getByText("ALERT")).toBeTruthy());
  });

  it("goes back to the login with a clear message on a wrong token", async () => {
    fakeServer("good");
    render(<App initialToken="bad" />);
    await waitFor(() => expect(screen.getByText("Wrong or expired viewer token.")).toBeTruthy());
    expect(screen.queryByText("machines")).toBeNull();
  });

  it("opens the detail view with charts and processes when a machine is clicked", async () => {
    fakeServer("good");
    const { container } = render(<App initialToken="good" />);
    await waitFor(() => expect(screen.getByText("ALERT")).toBeTruthy());

    fireEvent.click(screen.getByText("ALERT").closest("tr")!);
    await waitFor(() => expect(screen.getByText("chrome.exe (x14)")).toBeTruthy());
    expect(screen.getByText(/up 1d 2h 3m/)).toBeTruthy();
    expect(screen.getByText("Top programs by memory")).toBeTruthy();
    expect(screen.getByText("code.exe")).toBeTruthy();
    expect(screen.getByText("3.0 GB")).toBeTruthy();
    // 4 charts; the network chart has 2 lines (down and up): 5 lines in all
    await waitFor(() => expect(container.querySelectorAll("#detail svg").length).toBe(4));
    await waitFor(() => expect(container.querySelectorAll("#detail polyline").length).toBe(5));
    expect(container.innerHTML).not.toMatch(/NaN|Infinity|undefined/);
  });

  it("still works with a report from an older agent (no memory list, no program count)", async () => {
    const { top_memory: _drop, ...metrics } = report.metrics;
    const old = {
      ...report,
      metrics: { ...metrics, top_processes: [{ pid: 1, name: "old.exe", cpu_percent: 3, memory: 1024 }] },
    };
    fakeServer("good", old);
    const { container } = render(<App initialToken="good" />);
    await waitFor(() => expect(screen.getByText("ALERT")).toBeTruthy());
    fireEvent.click(screen.getByText("ALERT").closest("tr")!);
    await waitFor(() => expect(screen.getByText("old.exe")).toBeTruthy());
    expect(screen.getByText("No data yet.")).toBeTruthy();
    expect(container.innerHTML).not.toMatch(/NaN|Infinity|undefined/);
  });

  it("can be used with the keyboard", async () => {
    fakeServer("good");
    render(<App initialToken="good" />);
    await waitFor(() => expect(screen.getByText("ALERT")).toBeTruthy());
    const row = screen.getByText("ALERT").closest("tr")!;
    expect(row.getAttribute("tabindex")).toBe("0");
    fireEvent.keyDown(row, { key: "Enter" });
    await waitFor(() => expect(screen.getByText("chrome.exe (x14)")).toBeTruthy());
  });

  it("reports a network problem without losing the login", async () => {
    vi.stubGlobal("fetch", async () => {
      throw new Error("Failed to fetch");
    });
    render(<App initialToken="good" />);
    await waitFor(() => expect(screen.getByText(/Cannot reach the server: Failed to fetch/)).toBeTruthy());
    expect(screen.queryByLabelText("Viewer token")).toBeNull(); // logged in: the token box is hidden
  });

  it("announces only problems to screen readers, not the routine 'Updated' line", async () => {
    fakeServer("good");
    render(<App initialToken="good" />);
    await waitFor(() => expect(screen.getByText(/^Updated /)).toBeTruthy());
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.queryByRole("status")).toBeNull();
    cleanup();

    render(<App initialToken="bad" />);
    await waitFor(() => expect(screen.getByRole("alert").textContent).toBe("Wrong or expired viewer token."));
  });
});
