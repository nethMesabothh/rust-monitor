const UNITS = ["B", "KB", "MB", "GB", "TB"];

export function bytes(n: number): string {
  let i = 0;
  while (n >= 1024 && i < UNITS.length - 1) {
    n /= 1024;
    i++;
  }
  return `${n.toFixed(i === 0 ? 0 : 1)} ${UNITS[i]}`;
}

export const rate = (n: number): string => `${bytes(n)}/s`;
export const percent = (n: number): string => `${n.toFixed(0)}%`;

export function age(secs: number): string {
  if (secs < 60) return `${secs} s ago`;
  if (secs < 3600) return `${Math.floor(secs / 60)} min ago`;
  return `${Math.floor(secs / 3600)} h ago`;
}

export function duration(secs: number): string {
  const d = Math.floor(secs / 86400);
  const h = Math.floor((secs % 86400) / 3600);
  const m = Math.floor((secs % 3600) / 60);
  return `${d}d ${h}h ${m}m`;
}

/** Colour level of a meter: "" (fine), "warn" or "bad". */
export function level(p: number): "" | "warn" | "bad" {
  return p >= 90 ? "bad" : p >= 70 ? "warn" : "";
}

/** Reads `#token=...` from a link, once. Returns null if there is none. */
export function tokenFromHash(hash: string): string | null {
  const t = new URLSearchParams(hash.replace(/^#/, "")).get("token");
  return t && t.trim() ? t.trim() : null;
}
