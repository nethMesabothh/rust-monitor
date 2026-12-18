import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "../src/App";
import { isOn } from "./helpers";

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
const app = (name: string, windows: number, already_open = false) => ({ name, exe: `C:\\Apps\\${name}.exe`, windows, already_open });
const session = (id: string, created_unix: number, apps: ReturnType<typeof app>[]) => ({
  id, created_unix, reason: "timer", monitors: 2, apps_count: apps.length,
  windows_count: apps.reduce((n, a) => n + a.windows, 0), apps,
});
const full = session("session-200", 1_700_000_200, [app("Code", 2), app("chrome", 3, true), app("Postman", 1)]);
const thin = session("session-300", 1_700_000_300, [app("notes", 1)]);

let requests: string[];
let restores: unknown[];
let restoreStatus: object;

function fakeServer(workspace: object | Response, withTab = true) {
  requests = [];
  restores = [];
  restoreStatus = { running: false, report: null };
  vi.stubGlobal("fetch", async (url: string, init?: RequestInit) => {
    requests.push(`${init?.method ?? "GET"} ${url}`);
    if (url === "/api/v1/hosts") return Response.json([host]);
    if (url === "/api/v1/alerts") return Response.json([]);
    if (url === "/api/v1/hosts/local") return Response.json(report);
    if (url === "/api/v1/hosts/local/history") return Response.json([]);
    if (url === "/api/v1/local/info") return Response.json({ startup: false, disk: true, workspace: withTab });
    if (url === "/api/v1/local/update") return new Response("", { status: 404 });
    if (url === "/api/v1/local/workspace/restore" && init?.method === "POST") {
      restores.push(JSON.parse(String(init.body)));
      restoreStatus = {
        running: false,
        report: {
          finished_unix: 1, seconds: 4,
          results: [
            { name: "Code", outcome: "started", reason: null, windows_wanted: 2, windows_placed: 2 },
            { name: "Postman", outcome: "missing", reason: "the program's file is not there any more", windows_wanted: 1, windows_placed: 0 },
          ],
        },
      };
      return Response.json({ running: true, report: null }, { status: 202 });
    }
    if (url === "/api/v1/local/workspace/restore") return Response.json(restoreStatus);
    if (url === "/api/v1/local/workspace") return workspace instanceof Response ? workspace : Response.json(workspace);
    return new Response("", { status: 404 });
  });
}

async function openWorkspace() {
  render(<App initialToken="good" />);
  await waitFor(() => expect(screen.getByRole("button", { name: "Workspace" })).toBeTruthy());
  fireEvent.click(screen.getByRole("button", { name: "Workspace" }));
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("Workspace page", () => {
  it("has no Workspace tab when workspace memory is off", async () => {
    fakeServer({ sessions: [], default_id: null }, false);
    render(<App initialToken="good" />);
    await waitFor(() => expect(screen.getByRole("button", { name: "Disk" })).toBeTruthy());
    expect(screen.queryByRole("button", { name: "Workspace" })).toBeNull();
  });

  it("says so when nothing is saved yet", async () => {
    fakeServer({ sessions: [], default_id: null });
    await openWorkspace();
    expect(await screen.findByText(/Nothing saved yet/)).toBeTruthy();
  });

  it("shows the fullest session first, with counts, and ticks only programs that are not open", async () => {
    fakeServer({ sessions: [thin, full], default_id: "session-200" });
    await openWorkspace();
    expect(await screen.findByText("3 apps · 6 windows · 2 screens")).toBeTruthy();
    const code = screen.getByLabelText("Restore Code");
    const chrome = screen.getByLabelText("Restore chrome") as HTMLButtonElement;
    await waitFor(() => expect(isOn(code)).toBe(true));
    expect(isOn(chrome)).toBe(false);
    expect(chrome.disabled).toBe(true); // already running: restoring would not start it again
    expect(screen.getByText("already open")).toBeTruthy();
    expect(screen.getByText("Code").getAttribute("title")).toBe("C:\\Apps\\Code.exe");
  });

  it("switches to another session and ticks again", async () => {
    fakeServer({ sessions: [thin, full], default_id: "session-200" });
    await openWorkspace();
    await screen.findByLabelText("Restore Code");
    fireEvent.change(screen.getByLabelText("Choose a session"), { target: { value: "session-300" } });
    expect(await screen.findByText("1 app · 1 window · 2 screens")).toBeTruthy();
    expect(screen.queryByLabelText("Restore Code")).toBeNull();
    await waitFor(() => expect(isOn(screen.getByLabelText("Restore notes"))).toBe(true));
  });

  it("sends nothing until you confirm, then sends the session and the numbers of the ticked programs (never paths)", async () => {
    fakeServer({ sessions: [thin, full], default_id: "session-200" });
    await openWorkspace();
    await waitFor(() => expect(isOn(screen.getByLabelText("Restore Code"))).toBe(true));
    expect(requests.filter((r) => r.startsWith("POST"))).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "Restore 2 programs" })); // Code and Postman; chrome is open
    expect(restores.length).toBe(0);
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(restores.length).toBe(0);
    fireEvent.click(screen.getByRole("button", { name: "Restore 2 programs" }));
    fireEvent.click(screen.getByRole("button", { name: "Yes, open them" }));
    await waitFor(() => expect(restores.length).toBe(1));
    expect(restores[0]).toEqual({ session_id: "session-200", apps: [0, 2], confirm: true });
  });

  it("shows what happened to each program after a restore", async () => {
    fakeServer({ sessions: [full], default_id: "session-200" });
    await openWorkspace();
    await waitFor(() => expect(isOn(screen.getByLabelText("Restore Code"))).toBe(true));
    fireEvent.click(screen.getByRole("button", { name: "Restore 2 programs" }));
    fireEvent.click(screen.getByRole("button", { name: "Yes, open them" }));
    expect(await screen.findByText(/2 of 2 windows placed/, {}, { timeout: 4000 })).toBeTruthy();
    expect(screen.getByText(/file not found/)).toBeTruthy();
  });

  it("has nothing to restore when every program is unticked", async () => {
    fakeServer({ sessions: [full], default_id: "session-200" });
    await openWorkspace();
    await waitFor(() => expect(isOn(screen.getByLabelText("Restore Code"))).toBe(true));
    fireEvent.click(screen.getByLabelText("Restore Code"));
    fireEvent.click(screen.getByLabelText("Restore Postman"));
    expect((screen.getByRole("button", { name: "Restore 0 programs" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("explains what is saved behind the question mark", async () => {
    fakeServer({ sessions: [full], default_id: "session-200" });
    await openWorkspace();
    await screen.findByLabelText("Restore Code");
    expect(screen.queryByText(/no window titles/)).toBeNull();
    fireEvent.click(screen.getAllByRole("button", { name: "More info" })[0]);
    expect(await screen.findByText(/no window titles/)).toBeTruthy();
  });

  it("shows a problem instead of a blank page", async () => {
    fakeServer(new Response("", { status: 500 }));
    await openWorkspace();
    expect(await screen.findByRole("alert")).toBeTruthy();
  });
});
