import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { Sample } from "../src/api";
import { Chart } from "../src/Chart";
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
});
