import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "../src/App";

const host = {
  agent_id: "local", hostname: "PC", os: "Windows 11", cpu_percent: 1, mem_percent: 1, disk_percent: 1,
  last_seen_secs: 1, status: "ok", alerts: [],
};

const entry = (over: Record<string, unknown>) => ({
  id: "user-run:Discord", name: "Discord", command: '"C:\\Discord\\Update.exe" --start', source: "Registry (your account)",
  enabled: true, can_toggle: true, note: null, ...over,
});

interface Options {
  local?: boolean;
  entries?: ReturnType<typeof entry>[];
  toggle?: (body: { id: string; enabled: boolean }) => Response;
}

let posts: { id: string; enabled: boolean }[];

function fakeServer({ local = true, entries = [entry({})], toggle }: Options = {}) {
  posts = [];
  vi.stubGlobal("fetch", async (url: string, init?: RequestInit) => {
    if (url === "/api/v1/hosts") return Response.json([host]);
    if (url === "/api/v1/alerts") return Response.json([]);
    if (url === "/api/v1/local/info") return local ? Response.json({ startup: true }) : new Response("", { status: 404 });
    if (url === "/api/v1/local/startup") return Response.json({ supported: true, entries });
    if (url === "/api/v1/local/startup/toggle") {
      const body = JSON.parse(String(init?.body));
      posts.push(body);
      if (toggle) return toggle(body);
      return Response.json({ ...entries.find((e) => e.id === body.id)!, enabled: body.enabled });
    }
    return new Response("", { status: 404 });
  });
}

async function openStartupTab() {
  render(<App initialToken="good" />);
  await waitFor(() => expect(screen.getByText("Startup")).toBeTruthy());
  fireEvent.click(screen.getByText("Startup"));
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("Startup tab", () => {
  it("is not offered when the server is not in personal mode", async () => {
    fakeServer({ local: false });
    render(<App initialToken="good" />);
    await waitFor(() => expect(screen.getByText("Machines", { selector: "h2" })).toBeTruthy());
    expect(screen.queryByRole("navigation", { name: "Pages" })).toBeNull();
    expect(screen.queryByText("Startup")).toBeNull();
  });

  it("lists what starts at login, with the source and the state", async () => {
    fakeServer({
      entries: [
        entry({}),
        entry({ id: "user-run:Old", name: "Old tool", enabled: false, command: "old.exe" }),
        entry({ id: "machine-run:Driver", name: "Driver", source: "Registry (all users)", can_toggle: false, note: "Applies to all users: change it in Task Manager (needs an administrator)." }),
      ],
    });
    await openStartupTab();
    await waitFor(() => expect(screen.getByText("Discord")).toBeTruthy());
    expect(screen.getByText(/2 on of 3/)).toBeTruthy();
    expect(screen.getByText("Old tool")).toBeTruthy();
    expect(screen.getByText("Registry (all users)")).toBeTruthy();
    expect(screen.getByText(/Task Manager/)).toBeTruthy();
    // a locked entry has no switch button
    expect(screen.queryByLabelText("Turn off Driver")).toBeNull();
    expect(screen.getByLabelText("Turn off Discord")).toBeTruthy();
    expect(screen.getByLabelText("Turn on Old tool")).toBeTruthy();
  });

  it("switches an entry off and shows the new state", async () => {
    fakeServer();
    await openStartupTab();
    await waitFor(() => expect(screen.getByLabelText("Turn off Discord")).toBeTruthy());
    fireEvent.click(screen.getByLabelText("Turn off Discord"));
    await waitFor(() => expect(screen.getByLabelText("Turn on Discord")).toBeTruthy());
    expect(posts).toEqual([{ id: "user-run:Discord", enabled: false }]);
    expect(screen.getByText(/0 on of 1/)).toBeTruthy();
  });

  it("shows the server's reason when a switch is refused, and keeps the old state", async () => {
    fakeServer({ toggle: () => Response.json({ error: "Applies to all users" }, { status: 403 }) });
    await openStartupTab();
    await waitFor(() => expect(screen.getByLabelText("Turn off Discord")).toBeTruthy());
    fireEvent.click(screen.getByLabelText("Turn off Discord"));
    await waitFor(() => expect(screen.getByRole("alert").textContent).toMatch(/Could not change "Discord": Applies to all users/));
    expect(screen.getByLabelText("Turn off Discord")).toBeTruthy(); // unchanged
  });

  it("writes hostile program names as plain text, not as HTML", async () => {
    const hostile = '<img src=x onerror="window.__pwned=1">';
    fakeServer({ entries: [entry({ name: hostile, command: hostile })] });
    const { container } = render(<App initialToken="good" />);
    await waitFor(() => expect(screen.getByText("Startup")).toBeTruthy());
    fireEvent.click(screen.getByText("Startup"));
    await waitFor(() => expect(within(container.querySelector("#startup")!).getAllByText(hostile).length).toBeGreaterThan(0));
    expect(container.querySelector("#startup img")).toBeNull();
    expect((window as unknown as { __pwned?: number }).__pwned).toBeUndefined();
  });
});
