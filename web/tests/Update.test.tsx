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

let opened: number;

function fakeServer(update: () => Response, personal = true) {
  opened = 0;
  vi.stubGlobal("fetch", async (url: string, init?: RequestInit) => {
    if (url === "/api/v1/hosts") return Response.json([host]);
    if (url === "/api/v1/alerts") return Response.json([]);
    if (url === "/api/v1/hosts/local") return Response.json(report);
    if (url === "/api/v1/hosts/local/history") return Response.json([]);
    if (url === "/api/v1/local/info") return personal ? Response.json({ startup: false, disk: true }) : new Response("", { status: 404 });
    if (url === "/api/v1/local/update" && !init?.method) return update();
    if (url === "/api/v1/local/update/open") {
      opened++;
      return new Response(null, { status: 204 });
    }
    return new Response("", { status: 404 });
  });
}

const info = (over: object) => ({ current: "1.4.0", latest: "1.5.0", newer: true, enabled: true, problem: null, ...over });

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("Update note", () => {
  it("tells you a newer version is out and opens the download page on request", async () => {
    fakeServer(() => Response.json(info({})));
    render(<App initialToken="good" />);
    await waitFor(() => expect(screen.getByText(/Version 1.5.0 is out \(you have 1.4.0\)\./)).toBeTruthy());
    expect(opened).toBe(0); // nothing opens by itself
    fireEvent.click(screen.getByRole("button", { name: "Open the download page" }));
    await waitFor(() => expect(opened).toBe(1));
  });

  it("says nothing when you are up to date, when the check has a problem, or when it is off", async () => {
    for (const body of [info({ newer: false, latest: "1.4.0" }), info({ newer: false, latest: null, problem: "no public release found" }), info({ newer: false, enabled: false, latest: null })]) {
      fakeServer(() => Response.json(body));
      const { container } = render(<App initialToken="good" />);
      await waitFor(() => expect(screen.getByText("Top programs by CPU")).toBeTruthy());
      expect(container.textContent).not.toMatch(/is out|no public release/);
      cleanup();
    }
  });

  it("is quiet when the call itself fails, and is not asked outside personal mode", async () => {
    fakeServer(() => new Response("", { status: 500 }));
    const { container } = render(<App initialToken="good" />);
    await waitFor(() => expect(screen.getByText("Top programs by CPU")).toBeTruthy());
    expect(container.querySelector("[role=alert]")).toBeNull();
    cleanup();

    const asked = vi.fn(() => Response.json(info({})));
    fakeServer(asked, false);
    render(<App initialToken="good" />);
    await waitFor(() => expect(screen.getByText("OK")).toBeTruthy());
    expect(asked).not.toHaveBeenCalled();
  });
});
