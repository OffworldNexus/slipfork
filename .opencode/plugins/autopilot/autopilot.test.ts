import { expect, test } from "bun:test";
import { running, STUCK_AFTER_MS, verdict, type Check } from "./autopilot.ts";

const NOW = Date.parse("2026-12-10T18:00:00Z");
const ok: Check = { status: "COMPLETED", conclusion: "SUCCESS" };
const skipped: Check = { status: "COMPLETED", conclusion: "SKIPPED" };
const inProgress = (ageMs: number): Check => ({
  status: "IN_PROGRESS",
  conclusion: "",
  startedAt: new Date(NOW - ageMs).toISOString(),
});

test("a pull request is announced only once its checks settle", () => {
  expect(verdict([ok, skipped], NOW)).toBe("green");
  expect(verdict([ok, inProgress(60_000)], NOW)).toBe("pending");
  // No checks yet, or only skipped ones: nothing proves the head, so it is never green.
  expect(verdict([], NOW)).toBe("pending");
  expect(verdict([skipped], NOW)).toBe("pending");
});

test("one failed check is red at once, even while others still run", () => {
  expect(verdict([ok, { status: "COMPLETED", conclusion: "FAILURE" }, inProgress(60_000)], NOW)).toBe("red");
  expect(verdict([ok, { state: "ERROR" }], NOW)).toBe("red");
  expect(verdict([ok, { state: "PENDING" }], NOW)).toBe("pending");
});

test("a check pending past the limit is stuck, unless a younger one still runs", () => {
  const old = inProgress(STUCK_AFTER_MS + 1);
  expect(verdict([ok, old], NOW)).toBe("stuck");
  expect(verdict([ok, old, inProgress(60_000)], NOW)).toBe("pending");
});

test("a session runs from busy until idle, and an orphaned busy one does not count", () => {
  const at = (time: { updated: number; busy?: number; idle?: number }) => running({ id: "ses_x", time }, NOW);
  expect(at({ updated: NOW, busy: NOW - 1 })).toBe(true);
  expect(at({ updated: NOW, busy: NOW - 2, idle: NOW - 1 })).toBe(false);
  expect(at({ updated: NOW })).toBe(false);
  expect(at({ updated: NOW - 4 * 3_600_000, busy: NOW - 4 * 3_600_000 })).toBe(false);
});
