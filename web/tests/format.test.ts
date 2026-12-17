import { describe, expect, it } from "vitest";
import { age, bytes, duration, level, percent, rate, tokenFromHash } from "../src/format";

describe("format", () => {
  it("bytes picks the right unit", () => {
    expect(bytes(0)).toBe("0 B");
    expect(bytes(1536)).toBe("1.5 KB");
    expect(bytes(8 * 1024 ** 3)).toBe("8.0 GB");
    expect(bytes(5 * 1024 ** 5)).toBe("5120.0 TB"); // stops at TB
    expect(rate(2048)).toBe("2.0 KB/s");
  });

  it("age and duration", () => {
    expect(age(5)).toBe("5 s ago");
    expect(age(125)).toBe("2 min ago");
    expect(age(7300)).toBe("2 h ago");
    expect(duration(93784)).toBe("1d 2h 3m");
    expect(percent(24.6)).toBe("25%");
  });

  it("level thresholds match the server's alert limit of 90", () => {
    expect(level(69.9)).toBe("");
    expect(level(70)).toBe("warn");
    expect(level(89.9)).toBe("warn");
    expect(level(90)).toBe("bad");
  });

  it("reads the token from a link and ignores everything else", () => {
    expect(tokenFromHash("#token=abc123")).toBe("abc123");
    expect(tokenFromHash("token=abc123")).toBe("abc123");
    expect(tokenFromHash("#token=")).toBeNull();
    expect(tokenFromHash("#token=%20%20")).toBeNull();
    expect(tokenFromHash("#other=1")).toBeNull();
    expect(tokenFromHash("")).toBeNull();
  });
});
