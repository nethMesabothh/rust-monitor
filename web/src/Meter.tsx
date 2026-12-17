import { level } from "./format";

export function Meter({ value }: { value: number }) {
  const width = Math.max(0, Math.min(100, value));
  return (
    <span className="meter">
      <span className="track">
        <span className={`fill ${level(value)}`} style={{ width: `${width}%` }} />
      </span>
      <span className="val">{value.toFixed(1)}%</span>
    </span>
  );
}
