import { describe, expect, it } from "vitest";
import {
  formatCompact,
  formatCost,
  formatDuration,
  formatUptime,
} from "./format";

describe("formatCompact", () => {
  it.each([
    [0, "0"],
    [950, "950"],
    [1234, "1.2K"],
    [3_400_000, "3.4M"],
    [2_100_000_000, "2.1B"],
    [999_949, "999.9K"],
    [999_950, "1.0M"],
    [999_999, "1.0M"],
    [999_999_999, "1.0B"],
    [-999_999, "-1.0M"],
  ])("%i -> %s", (n, expected) => {
    expect(formatCompact(n)).toBe(expected);
  });
});

describe("formatCost", () => {
  it.each([
    [0, "$0.00"],
    [12.345, "$12.35"],
    [0.0042, "$0.0042"],
  ])("%d -> %s", (n, expected) => {
    expect(formatCost(n)).toBe(expected);
  });
});

describe("formatDuration", () => {
  it("formats ms and clamps negatives", () => {
    expect(formatDuration(90_000_000)).toBe("1d 1h");
    expect(formatDuration(-5)).toBe("0s");
  });
});

describe("formatUptime", () => {
  it.each([
    [0, "0s"],
    [45, "45s"],
    [125, "2m 5s"],
    [3600, "1h 0m"],
    [3725, "1h 2m"],
    [90_061, "1d 1h"],
  ])("%i seconds -> %s", (seconds, expected) => {
    expect(formatUptime(seconds)).toBe(expected);
  });
});
