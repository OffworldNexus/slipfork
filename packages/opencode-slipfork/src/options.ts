/**
 * The plugin's options (the `options` of its entry in `plugins`), read once at load.
 *
 * `sandbox` is on only when it is `true`. Any other value stops the plugin before it installs a
 * hook, so a mistyped option cannot leave a session without the sandbox.
 */

export interface PluginOptions {
  /** The `slipfork` binary the option names; undefined means look it up on `PATH`. */
  readonly binary: string | undefined;
  readonly sandbox: boolean;
}

export type ParsedOptions =
  | { readonly ok: true; readonly value: PluginOptions }
  | { readonly ok: false; readonly message: string };

/** Parse the raw options object; a non-string `binary` is ignored, as it always was. */
export function parseOptions(raw: unknown): ParsedOptions {
  const record = typeof raw === "object" && raw !== null ? (raw as Record<string, unknown>) : {};
  const { binary, sandbox } = record;
  if (sandbox !== undefined && typeof sandbox !== "boolean") {
    return {
      ok: false,
      message:
        'option sandbox must be true or false, so the plugin is not loaded. next: set "sandbox": true in the plugin options, or remove the option',
    };
  }
  return {
    ok: true,
    value: {
      binary: typeof binary === "string" ? binary : undefined,
      sandbox: sandbox === true,
    },
  };
}
