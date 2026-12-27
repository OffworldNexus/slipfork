/**
 * The plugin's options (the `options` of its entry in `plugins`), read once at load.
 *
 * The one option is `binary`: the `slipfork` executable to run. Without it the plugin looks the
 * binary up on `PATH`. A non-string `binary` is ignored.
 */

export interface PluginOptions {
  /** The `slipfork` binary the option names; undefined means look it up on `PATH`. */
  readonly binary: string | undefined;
}

/** Read the raw options object. */
export function readOptions(raw: unknown): PluginOptions {
  const record = typeof raw === "object" && raw !== null ? (raw as Record<string, unknown>) : {};
  const { binary } = record;
  return { binary: typeof binary === "string" ? binary : undefined };
}
