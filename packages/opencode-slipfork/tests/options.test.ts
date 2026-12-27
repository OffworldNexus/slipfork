import { describe, expect, test } from "bun:test";

import { readOptions } from "../src/options.ts";

describe("plugin options", () => {
  test("the binary option names the slipfork executable; without it the lookup uses PATH", () => {
    expect(readOptions(undefined)).toEqual({ binary: undefined });
    expect(readOptions({ binary: "/opt/slipfork" })).toEqual({ binary: "/opt/slipfork" });
  });

  test("a non-string binary is ignored", () => {
    expect(readOptions({ binary: 3 })).toEqual({ binary: undefined });
  });

  test("other keys are ignored", () => {
    expect(readOptions({ unrelated: true })).toEqual({ binary: undefined });
  });
});
