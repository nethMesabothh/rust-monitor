import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "../src/App";

const host = {
  agent_id: "local", hostname: "PC", os: "Windows 11", cpu_percent: 95, mem_percent: 91, disk_percent: 1,
  last_seen_secs: 1, status: "alert", alerts: [],
};
const chrome = { pid: 1, name: "chrome.exe", cpu_percent: 42, memory: 4 * 1024 ** 3, count: 14 };
const report = {
  info: { hostname: "PC", os_name: "Windows", os_version: "11", kernel_version: "1", cpu_arch: "x86_64", uptime_secs: 5 },
  metrics: {
    cpu_percent: 95, logical_cores: 4, mem_used: 91, mem_total: 100, disk_used: 1, disk_total: 2, net_rx_per_sec: 0, net_tx_per_sec: 0,
    top_processes: [chrome], top_memory: [chrome], drives: [],
  },
};
const alert = (kind: string, message: string) => ({ agent_id: "local", hostname: "PC", kind, message, since_secs: 5 });

let closes: unknown[];

function fakeServer(opts: { personal?: boolean; alerts?: object[]; closeAnswer?: () => Response } = {}) {
  closes = [];
  const { personal = true, alerts = [], closeAnswer } = opts;
  vi.stubGlobal("fetch", async (url: string, init?: RequestInit) => {
    if (url === "/api/v1/hosts") return Response.json([host]);
    if (url === "/api/v1/alerts") return Response.json(alerts);
    if (url === "/api/v1/hosts/local") return Response.json(report);
    if (url === "/api/v1/hosts/local/history") return Response.json([]);
    if (url === "/api/v1/local/info") return personal ? Response.json({ startup: false, disk: true }) : new Response("", { status: 404 });
    if (url === "/api/v1/local/process/close") {
      closes.push(JSON.parse(String(init?.body)));
      return closeAnswer ? closeAnswer() : Response.json({ matched: 14, protected: 0, asked: 3, ended: 0 });
    }
    return new Response("", { status: 404 });
  });
}

async function openDetail(personal = true) {
  render(<App initialToken="good" />);
  if (!personal) {
    // several-machine mode: pick the machine from the list
    await waitFor(() => expect(screen.getByText("ALERT")).toBeTruthy());
    fireEvent.click(screen.getByText("ALERT").closest("tr")!);
  } // personal mode with one PC: its details open by themselves
  await waitFor(() => expect(screen.getByText("Top programs by CPU")).toBeTruthy());
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("Close a program", () => {
  it("asks first, and sends nothing until you press Close in the question", async () => {
    fakeServer();
    await openDetail();
    const buttons = await screen.findAllByRole("button", { name: "Close chrome.exe" });
    expect(buttons.length).toBe(2); // CPU table and memory table
    fireEvent.click(buttons[0]);
    expect(screen.getByText(/Close chrome.exe \(14 running\)\? Unsaved work may be lost\./)).toBeTruthy();
    expect(closes).toEqual([]); // the first press only asks
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(closes).toEqual([]);
    expect(screen.getAllByRole("button", { name: "Close chrome.exe" }).length).toBe(2);
  });

  it("closes gently first, and force close is a separate press", async () => {
    fakeServer();
    await openDetail();
    fireEvent.click((await screen.findAllByRole("button", { name: "Close chrome.exe" }))[0]);
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.getByText(/Asked chrome.exe to close\./)).toBeTruthy());
    expect(closes).toEqual([{ name: "chrome.exe", force: false }]);
    fireEvent.click(screen.getByRole("button", { name: "Force close" }));
    await waitFor(() => expect(closes).toEqual([{ name: "chrome.exe", force: false }, { name: "chrome.exe", force: true }]));
  });

  it("says so when a program has no window, and shows the server's reason when it is protected", async () => {
    fakeServer({ closeAnswer: () => Response.json({ matched: 1, protected: 0, asked: 0, ended: 0 }) });
    await openDetail();
    fireEvent.click((await screen.findAllByRole("button", { name: "Close chrome.exe" }))[0]);
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.getByText(/chrome.exe has no window to close\./)).toBeTruthy());
    cleanup();

    fakeServer({ closeAnswer: () => Response.json({ error: "Not closed: this is a Windows program." }, { status: 403 }) });
    await openDetail();
    fireEvent.click((await screen.findAllByRole("button", { name: "Close chrome.exe" }))[0]);
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("Not closed: this is a Windows program."));
  });

  it("has no Close buttons outside personal mode", async () => {
    fakeServer({ personal: false });
    await openDetail(false);
    expect(screen.queryByRole("button", { name: /^Close / })).toBeNull();
    expect(screen.queryByLabelText("What is slowing your PC")).toBeNull();
  });
});

describe("Slow-PC helper", () => {
  it("names who causes a CPU or memory alert, in plain words, with a Close button", async () => {
    fakeServer({ alerts: [alert("cpu", "CPU at 95% (limit 90%): chrome.exe (x14) 42%"), alert("memory", "Memory at 91% (limit 90%): chrome.exe (x14) 4.0 GB")] });
    await openDetail();
    const box = screen.getByLabelText("What is slowing your PC");
    expect(box.textContent).toContain("chrome.exe (x14) uses 42% of your processor.");
    expect(box.textContent).toContain("chrome.exe (x14) uses 4.0 GB of memory.");
    expect(box.textContent).not.toMatch(/safe to close/i);
    expect(box.querySelectorAll("button").length).toBe(2);
  });

  it("stays away when no program stands out or the alert is about the disk", async () => {
    fakeServer({ alerts: [alert("disk", "Disk at 95% (limit 90%)")] });
    await openDetail();
    expect(screen.queryByLabelText("What is slowing your PC")).toBeNull();
  });
});
