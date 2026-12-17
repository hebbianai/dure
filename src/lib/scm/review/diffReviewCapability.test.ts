import { describe, expect, it, vi } from "vitest";
import {
  availableStandaloneDiff,
  DiffReviewCapabilityCache,
  diffReviewCapabilityFromGitProbe,
  probesOnList,
  standaloneDiffKey,
  standaloneDiffSource,
} from "@/lib/scm/review/diffReviewCapability";

const local = (cwd: string) => ({ cwd });

describe("standaloneDiffSource", () => {
  it("takes a plain terminal's exact folder, on this computer or on its SSH Host", () => {
    expect(
      standaloneDiffSource({ kind: "term", cwd: "/repo/worktree " }),
    ).toEqual({ cwd: "/repo/worktree " });
    expect(
      standaloneDiffSource({
        kind: "term",
        cwd: "/srv/worktree",
        hostId: "ssh-host",
      }),
    ).toEqual({ cwd: "/srv/worktree", hostId: "ssh-host" });
  });

  it("gives no source to an Agent row or a row without a folder", () => {
    expect(
      standaloneDiffSource({ kind: "agent", cwd: "/repo/worktree" }),
    ).toBeUndefined();
    expect(standaloneDiffSource({ kind: "term", cwd: "  " })).toBeUndefined();
    expect(
      standaloneDiffSource({ kind: "term", hostId: "ssh-host" }),
    ).toBeUndefined();
  });
});

describe("standaloneDiffKey", () => {
  it("keeps the same path on another Host or on this computer apart", () => {
    const keys = new Set([
      standaloneDiffKey({ cwd: "/repo" }),
      standaloneDiffKey({ cwd: "/repo", hostId: "host-a" }),
      standaloneDiffKey({ cwd: "/repo", hostId: "host-b" }),
    ]);
    expect(keys.size).toBe(3);
    expect(standaloneDiffKey({ cwd: "/repo", hostId: "host-a" })).toBe(
      standaloneDiffKey({ hostId: "host-a", cwd: "/repo" }),
    );
  });
});

describe("probesOnList", () => {
  it("probes a local folder when it is listed and a Host's folder only from its menu", () => {
    expect(probesOnList({ cwd: "/repo" })).toBe(true);
    expect(probesOnList({ cwd: "/repo", hostId: "host-a" })).toBe(false);
  });
});

describe("availableStandaloneDiff", () => {
  const remote = { kind: "term", cwd: "/repo", hostId: "host-a" };

  it("gives the source only once git answered for that Host and folder", () => {
    expect(availableStandaloneDiff(remote, new Map())).toBeUndefined();
    expect(
      availableStandaloneDiff(
        remote,
        new Map([
          [
            standaloneDiffKey({ cwd: "/repo", hostId: "host-a" }),
            { status: "available", worktreePath: "/repo" },
          ],
        ]),
      ),
    ).toEqual({ cwd: "/repo", hostId: "host-a" });
  });

  it("does not take a local answer for a remote folder with the same path", () => {
    const capabilities = new Map([
      [
        standaloneDiffKey({ cwd: "/repo" }),
        { status: "available" as const, worktreePath: "/repo" },
      ],
      [
        standaloneDiffKey({ cwd: "/repo", hostId: "host-a" }),
        { status: "unavailable" as const },
      ],
    ]);
    expect(availableStandaloneDiff(remote, capabilities)).toBeUndefined();
    expect(
      availableStandaloneDiff({ kind: "term", cwd: "/repo" }, capabilities),
    ).toEqual({ cwd: "/repo" });
  });
});

describe("diffReviewCapabilityFromGitProbe", () => {
  it("accepts a Git root while preserving legitimate trailing path spaces", () => {
    expect(
      diffReviewCapabilityFromGitProbe({
        code: 0,
        stdout: "/repo/worktree \r\n",
      }),
    ).toEqual({
      status: "available",
      worktreePath: "/repo/worktree ",
    });
  });

  it("fails closed for Git failures and empty output", () => {
    expect(diffReviewCapabilityFromGitProbe({ code: 128, stdout: "" })).toEqual({
      status: "unavailable",
    });
    expect(diffReviewCapabilityFromGitProbe({ code: 0, stdout: "\n" })).toEqual({
      status: "unavailable",
    });
  });
});

describe("DiffReviewCapabilityCache", () => {
  it("deduplicates concurrent probes for the same source", async () => {
    let resolveProbe:
      | ((value: { status: "available"; worktreePath: string }) => void)
      | undefined;
    const run = vi.fn(
      () =>
        new Promise<{ status: "available"; worktreePath: string }>((resolve) => {
          resolveProbe = resolve;
        }),
    );
    const cache = new DiffReviewCapabilityCache();

    const first = cache.probe(local("/repo/subdir"), run);
    const second = cache.probe(local("/repo/subdir"), run);
    expect(run).toHaveBeenCalledOnce();

    resolveProbe?.({ status: "available", worktreePath: "/repo" });
    await expect(Promise.all([first, second])).resolves.toEqual([
      { status: "available", worktreePath: "/repo" },
      { status: "available", worktreePath: "/repo" },
    ]);
  });

  it("keeps late results attached only to their exact folder", async () => {
    let resolveOld:
      | ((value: { status: "available"; worktreePath: string }) => void)
      | undefined;
    const cache = new DiffReviewCapabilityCache();
    const old = cache.probe(local("/old/repo"),
      () =>
        new Promise<{ status: "available"; worktreePath: string }>((resolve) => {
          resolveOld = resolve;
        }),
    );
    await cache.probe(local("/new/not-a-repo"), async () => ({ status: "unavailable" }));

    expect(cache.read(local("/new/not-a-repo"))).toEqual({ status: "unavailable" });
    expect(cache.read(local("/old/repo"))).toBeUndefined();

    resolveOld?.({ status: "available", worktreePath: "/old/repo" });
    await old;

    expect(cache.read(local("/old/repo"))).toEqual({
      status: "available",
      worktreePath: "/old/repo",
    });
    expect(cache.read(local("/new/not-a-repo"))).toEqual({ status: "unavailable" });
  });

  it("expires stale results and bounds source history with LRU eviction", async () => {
    let now = 100;
    const cache = new DiffReviewCapabilityCache({
      maxEntries: 2,
      ttlMs: 10,
      now: () => now,
    });
    const run = vi.fn(async ({ cwd }: { cwd: string }) => ({
      status: "available" as const,
      worktreePath: cwd,
    }));

    await cache.probe(local("/one"), run);
    await cache.probe(local("/two"), run);
    expect(cache.read(local("/one"))).toEqual({ status: "available", worktreePath: "/one" });
    await cache.probe(local("/three"), run);
    expect(cache.read(local("/two"))).toBeUndefined();

    now = 111;
    expect(cache.read(local("/one"))).toBeUndefined();
    await cache.probe(local("/one"), run);
    expect(run).toHaveBeenCalledTimes(4);
  });

  it("keeps a Host's answer apart from a local folder with the same path", async () => {
    const cache = new DiffReviewCapabilityCache();
    const run = vi.fn(async ({ hostId }: { hostId?: string }) =>
      hostId
        ? ({ status: "available", worktreePath: "/repo" } as const)
        : ({ status: "unavailable" } as const),
    );

    await cache.probe({ cwd: "/repo", hostId: "host-a" }, run);
    await cache.probe(local("/repo"), run);

    expect(run).toHaveBeenCalledTimes(2);
    expect(cache.read({ cwd: "/repo", hostId: "host-a" })).toEqual({
      status: "available",
      worktreePath: "/repo",
    });
    expect(cache.read(local("/repo"))).toEqual({ status: "unavailable" });
    expect(cache.read({ cwd: "/repo", hostId: "host-b" })).toBeUndefined();
  });
});
