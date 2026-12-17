import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { Sample } from "../src/api";
import { Chart, GAP_SECS, segments, spanLabel } from "../src/Chart";
import { percent } from "../src/format";

const s = (t: number, cpu: number): Sample => ({ t, cpu, mem: 0, disk: 0, rx: 0, tx: 0 });
const series = [{ label: "CPU", key: "cpu" as const, cls: "s0", fmt: percent }];

function draw(samples: Sample[]) {
  return render(<Chart title="CPU" samples={samples} series={series} max={100} fmtAxis={percent} />);
}

describe("Chart", () => {
  it("says it is waiting when there is no data", () => {
    const { container } = draw([]);
    expect(container.textContent).toContain("waiting for data");
    expect(container.querySelector("polyline")).toBeNull();
  });

  it("draws a dot for one sample and a line for two", () => {
    const one = draw([s(100, 50)]);
    expect(one.container.querySelectorAll("circle")).toHaveLength(1);
    expect(one.container.querySelector("polyline")).toBeNull();
    one.unmount();

    const two = draw([s(100, 0), s(110, 100)]);
    const pts = two.container.querySelector("polyline")!.getAttribute("points")!;
    expect(pts.split(" ")).toHaveLength(2);
    // 0% is at the bottom of the plot, 100% at the top
    const [first, second] = pts.split(" ").map((p) => Number(p.split(",")[1]));
    expect(first).toBeGreaterThan(second);
  });

  it("never produces NaN, even with one repeated timestamp or a value above the axis", () => {
    const { container } = draw([s(100, 50), s(100, 500)]);
    expect(container.innerHTML).not.toMatch(/NaN|Infinity|undefined/);
  });

  it("shows the latest value in the legend and the time span", () => {
    const { container } = draw([s(0, 10), s(600, 42)]);
    expect(container.textContent).toContain("CPU 42%");
    expect(container.textContent).toContain("-10 min");
  });

  it("draws a pause as a gap: two separate lines, never one line across the hole", () => {
    const { container } = draw([s(0, 10), s(30, 20), s(60, 30), s(60 + GAP_SECS + 1, 40), s(150 + GAP_SECS, 50)]);
    expect(container.querySelectorAll("polyline")).toHaveLength(2);
  });

  it("a lone sample after a gap becomes a dot", () => {
    const { container } = draw([s(0, 10), s(30, 20), s(10_000, 5)]);
    expect(container.querySelectorAll("polyline")).toHaveLength(1);
    expect(container.querySelectorAll("circle")).toHaveLength(1);
  });

  it("labels the time span in seconds, minutes or hours", () => {
    expect(spanLabel(45)).toBe("-45 s");
    expect(spanLabel(600)).toBe("-10 min");
    expect(spanLabel(7200)).toBe("-2 h");
    expect(spanLabel(86_400)).toBe("-24 h");
  });

  it("segments: samples exactly GAP_SECS apart stay together", () => {
    expect(segments([s(0, 1), s(GAP_SECS, 2)])).toHaveLength(1);
    expect(segments([s(0, 1), s(GAP_SECS + 1, 2)])).toHaveLength(2);
    expect(segments([])).toEqual([]);
  });
});
