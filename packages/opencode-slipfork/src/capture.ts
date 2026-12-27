/**
 * One CLI stream, bounded for the model: the head and the tail are kept and the middle is counted.
 *
 * Owner lines (`slipfork owners`: a refused path, or a locked file an owner holds) are pinned while the
 * stream arrives, so the bound never drops them. The renderer appends each pinned line the kept text
 * lacks, and says how many owner lines the pin cap cut.
 */

/** Characters kept from the start and from the end of one command's output; the middle is elided. */
export const OUTPUT_HEAD_CHARS = 16_384;
export const OUTPUT_TAIL_CHARS = 16_384;

const PINNED_MAX_LINES = 40;
const PINNED_MAX_CHARS = 8_192;

/** The prefix `slipfork` prints for a refused owned path (`owners/fork.rs`). */
const OWNER_PREFIX = "this fork may not change ";
/** The suffix of the lock hint for a locked owned path (`owners/lock.rs`). */
const OWNER_SUFFIX = ", and this fork does not have that identity";

/** One bounded stream: the kept text, the characters elided, and the owner lines pinned whole. */
export interface Captured {
  readonly text: string;
  readonly elidedChars: number;
  readonly pinned: readonly string[];
  /** Owner lines the pin cap cut; zero when every owner line was pinned. */
  readonly pinnedDropped: number;
}

/** One finished CLI run; both streams are already bounded. */
export interface CapturedRun {
  readonly exitCode: number;
  readonly stdout: Captured;
  readonly stderr: Captured;
}

/** `true` for a line `slipfork` prints about an owned path it refused or could not write. */
export function isOwnerLine(line: string): boolean {
  const text = line.trim();
  return text.startsWith(OWNER_PREFIX) || text.endsWith(OWNER_SUFFIX);
}

/** `true` for a line that starts with a `next:` remedy. */
export function isNextLine(line: string): boolean {
  return line.trimStart().startsWith("next:");
}

/** Pins owner lines, and the `next:` line the CLI prints directly under one, in stream order. */
class PinKeeper {
  readonly lines: string[] = [];
  dropped = 0;
  private chars = 0;
  private afterOwner = false;

  feed(line: string): void {
    const owner = isOwnerLine(line);
    const pin = owner || (this.afterOwner && isNextLine(line));
    this.afterOwner = owner;
    if (!pin) return;
    if (this.lines.length >= PINNED_MAX_LINES || this.chars + line.length > PINNED_MAX_CHARS) {
      this.dropped += 1;
      return;
    }
    this.lines.push(line);
    this.chars += line.length;
  }

  copy(): PinKeeper {
    const next = new PinKeeper();
    next.lines.push(...this.lines);
    next.dropped = this.dropped;
    next.chars = this.chars;
    next.afterOwner = this.afterOwner;
    return next;
  }
}

/** Keeps the first and the last characters of a stream, counts what it elided, and pins owner lines. */
export class BoundedCapture {
  private head = "";
  private tail = "";
  private total = 0;
  private partial = "";
  private readonly pins = new PinKeeper();

  append(chunk: string): void {
    this.total += chunk.length;
    let rest = chunk;
    const room = OUTPUT_HEAD_CHARS - this.head.length;
    if (room > 0) {
      this.head += rest.slice(0, room);
      rest = rest.slice(room);
    }
    if (rest.length > 0) this.tail = (this.tail + rest).slice(-OUTPUT_TAIL_CHARS);
    const lines = (this.partial + chunk).split("\n");
    this.partial = (lines.pop() ?? "").slice(-OUTPUT_TAIL_CHARS);
    for (const line of lines) this.pins.feed(line);
  }

  result(): Captured {
    const kept = this.head.length + this.tail.length;
    const elidedChars = this.total - kept;
    const pins = this.pins.copy();
    if (this.partial.length > 0) pins.feed(this.partial);
    const pinned = pins.lines;
    const pinnedDropped = pins.dropped;
    if (elidedChars === 0) {
      return { text: this.head + this.tail, elidedChars: 0, pinned, pinnedDropped };
    }
    return {
      text: `${this.head}\n… ${elidedChars} characters elided …\n${this.tail}`,
      elidedChars,
      pinned,
      pinnedDropped,
    };
  }
}
