export type DiffReviewCapability =
  | { readonly status: "available"; readonly worktreePath: string }
  | { readonly status: "unavailable" };

export interface GitProbeResult {
  readonly code: number;
  readonly stdout: string;
}

export interface DiffReviewSpaceCandidate {
  readonly kind: string;
  readonly cwd?: string;
  readonly hostId?: string;
}

/** Where a standalone session's Diff review reads: its folder, on the SSH
 *  Host `hostId` names, or on this computer when there is none. */
export interface StandaloneDiffSource {
  readonly cwd: string;
  readonly hostId?: string;
}

/** The Diff source of a plain terminal row, local or on an SSH Host; none for
 *  an Agent (its review follows its worktree) or a row without a folder. The
 *  folder is kept exactly: trailing spaces are part of a legitimate path. */
export function standaloneDiffSource(
  candidate: DiffReviewSpaceCandidate,
): StandaloneDiffSource | undefined {
  if (candidate.kind !== "term") return undefined;
  const cwd = candidate.cwd;
  if (!cwd?.trim()) return undefined;
  return candidate.hostId ? { cwd, hostId: candidate.hostId } : { cwd };
}

/** One key per Host and folder, so a remote folder and a local one with the
 *  same path never share an answer. */
export function standaloneDiffKey(source: StandaloneDiffSource): string {
  return JSON.stringify([source.hostId ?? null, source.cwd]);
}

/** Whether a source is probed as soon as Spaces lists its row. A folder on
 *  this computer is; a folder on an SSH Host is probed only when its row's
 *  menu opens, so a Space full of remote shells makes no SSH calls in the
 *  background (as #2006 cut for other remote reads). */
export function probesOnList(source: StandaloneDiffSource): boolean {
  return !source.hostId;
}

/** The row's Diff source once git has said its folder is in a worktree;
 *  undefined while it hasn't, or when it said no. */
export function availableStandaloneDiff(
  candidate: DiffReviewSpaceCandidate,
  capabilities: ReadonlyMap<string, DiffReviewCapability>,
): StandaloneDiffSource | undefined {
  const source = standaloneDiffSource(candidate);
  return source &&
    capabilities.get(standaloneDiffKey(source))?.status === "available"
    ? source
    : undefined;
}

export function diffReviewCapabilityFromGitProbe(
  result: GitProbeResult,
): DiffReviewCapability {
  if (result.code !== 0) return { status: "unavailable" };
  // Only git's line ending is removed. Trimming a legitimate trailing space
  // in the path would name another worktree.
  const worktreePath = result.stdout.replace(/[\r\n]+$/u, "");
  return worktreePath
    ? { status: "available", worktreePath }
    : { status: "unavailable" };
}

type Probe = (source: StandaloneDiffSource) => Promise<DiffReviewCapability>;

interface CacheEntry {
  readonly inFlight?: Promise<DiffReviewCapability>;
  readonly value?: DiffReviewCapability;
  readonly expiresAt: number;
}

export interface DiffReviewCapabilityCacheOptions {
  readonly maxEntries?: number;
  readonly ttlMs?: number;
  readonly now?: () => number;
}

/**
 * A small TTL/LRU cache that deduplicates the Git capability probe of each
 * Diff source.
 *
 * A result belongs only to the Host and folder it was asked for: a late
 * probe of an earlier folder never makes a new one available, and an evicted
 * in-flight probe does not come back into the cache.
 */
export class DiffReviewCapabilityCache {
  private readonly entries = new Map<string, CacheEntry>();
  private readonly maxEntries: number;
  private readonly ttlMs: number;
  private readonly now: () => number;

  constructor(options: DiffReviewCapabilityCacheOptions = {}) {
    this.maxEntries = Math.max(1, options.maxEntries ?? 128);
    this.ttlMs = Math.max(0, options.ttlMs ?? 30_000);
    this.now = options.now ?? Date.now;
  }

  read(source: StandaloneDiffSource): DiffReviewCapability | undefined {
    const key = standaloneDiffKey(source);
    const entry = this.entries.get(key);
    if (!entry?.value) return undefined;
    if (entry.expiresAt <= this.now()) {
      this.entries.delete(key);
      return undefined;
    }
    this.touch(key, entry);
    return entry.value;
  }

  probe(source: StandaloneDiffSource, run: Probe): Promise<DiffReviewCapability> {
    if (!source.cwd.trim()) return Promise.resolve({ status: "unavailable" });

    const key = standaloneDiffKey(source);
    const entry = this.entries.get(key);
    if (entry?.inFlight) {
      this.touch(key, entry);
      return entry.inFlight;
    }
    const cached = this.read(source);
    if (cached) return Promise.resolve(cached);

    const request = run(source).catch(() => ({ status: "unavailable" }) as const);
    this.touch(key, { inFlight: request, expiresAt: 0 });
    void request.then((value) => {
      const current = this.entries.get(key);
      if (current?.inFlight !== request) return;
      this.touch(key, {
        value,
        expiresAt: this.now() + this.ttlMs,
      });
    });
    return request;
  }

  private touch(key: string, entry: CacheEntry) {
    this.entries.delete(key);
    this.entries.set(key, entry);
    while (this.entries.size > this.maxEntries) {
      const oldest = this.entries.keys().next().value;
      if (oldest === undefined) break;
      this.entries.delete(oldest);
    }
  }
}
