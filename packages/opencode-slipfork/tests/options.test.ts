import { describe, expect, test } from "bun:test";

import { parseOptions } from "../src/options.ts";

describe("plugin options", () => {
  test("sandbox mode is off unless the option is true", () => {
    expect(parseOptions(undefined)).toEqual({
      ok: true,
      value: { binary: undefined, sandbox: false },
    });
    expect(parseOptions({ binary: "/opt/slipfork" })).toEqual({
      ok: true,
      value: { binary: "/opt/slipfork", sandbox: false },
    });
    expect(parseOptions({ sandbox: false })).toMatchObject({ ok: true, value: { sandbox: false } });
  });

  test("sandbox true turns the sandbox on, with the binary the option names", () => {
    expect(parseOptions({ sandbox: true, binary: "/opt/slipfork" })).toEqual({
      ok: true,
      value: { binary: "/opt/slipfork", sandbox: true },
    });
  });

  test("a non-string binary is ignored, as before", () => {
    expect(parseOptions({ binary: 3 })).toMatchObject({ ok: true, value: { binary: undefined } });
  });

  test("a sandbox value that is not a boolean stops the plugin, with the remedy", () => {
    const parsed = parseOptions({ sandbox: "true" });
    expect(parsed.ok).toBe(false);
    if (parsed.ok) return;
    expect(parsed.message).toMatch(/sandbox must be true or false/);
    expect(parsed.message).toContain("next: set");
  });
});
