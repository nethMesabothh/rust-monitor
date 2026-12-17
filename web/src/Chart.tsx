import type { Sample } from "./api";

export interface Series {
  label: string;
  key: "cpu" | "mem" | "disk" | "rx" | "tx";
  cls: string;
  fmt: (v: number) => string;
}

interface Props {
  title: string;
  samples: Sample[];
  series: Series[];
  /** Fixed top of the y-axis (e.g. 100 for percent). Omit for an automatic axis. */
  max?: number;
  fmtAxis: (v: number) => string;
}

const W = 600;
const H = 150;
const PAD = { l: 44, r: 8, t: 8, b: 20 };

/** A line chart drawn as plain SVG: no chart library needed. */
export function Chart({ title, samples, series, max, fmtAxis }: Props) {
  const last = samples[samples.length - 1];
  const top =
    max ?? Math.max(1, ...samples.flatMap((p) => series.map((s) => p[s.key]))) * 1.1;
  const y = (v: number) => PAD.t + (1 - Math.min(v, top) / top) * (H - PAD.t - PAD.b);

  const t0 = samples[0]?.t ?? 0;
  const span = Math.max(1, (last?.t ?? 0) - t0);
  const x = (t: number) => PAD.l + ((t - t0) / span) * (W - PAD.l - PAD.r);

  return (
    <div className="chart">
      <h3>
        {title}
        <span className="legend">
          {series.map((s) => (
            <span key={s.key} className={s.cls}>
              {s.label} {last ? s.fmt(last[s.key]) : "-"}
            </span>
          ))}
        </span>
      </h3>
      <svg viewBox={`0 0 ${W} ${H}`} role="img" aria-label={`${title} over time`}>
        {[0, 0.5, 1].map((f) => (
          <g key={f}>
            <line className="grid" x1={PAD.l} x2={W - PAD.r} y1={y(top * f)} y2={y(top * f)} />
            <text x={PAD.l - 4} y={y(top * f) + 3} textAnchor="end">
              {fmtAxis(top * f)}
            </text>
          </g>
        ))}
        {samples.length === 0 && (
          <text x={W / 2} y={H / 2} textAnchor="middle">
            waiting for data...
          </text>
        )}
        {samples.length === 1 &&
          series.map((s) => (
            <circle key={s.key} className={s.cls} cx={x(samples[0].t)} cy={y(samples[0][s.key])} r={3} />
          ))}
        {samples.length > 1 &&
          series.map((s) => (
            <polyline
              key={s.key}
              className={s.cls}
              points={samples.map((p) => `${x(p.t).toFixed(1)},${y(p[s.key]).toFixed(1)}`).join(" ")}
            />
          ))}
        {samples.length > 0 && (
          <>
            <text x={PAD.l} y={H - 5}>
              {span >= 120 ? `-${Math.round(span / 60)} min` : `-${span} s`}
            </text>
            <text x={W - PAD.r} y={H - 5} textAnchor="end">
              now
            </text>
          </>
        )}
      </svg>
    </div>
  );
}
