import { describe, expect, it } from "vitest";
import { formatUptime } from "./format";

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
