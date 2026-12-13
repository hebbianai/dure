import { describe, expect, it } from "vitest";
import { preparePnpm } from "./ci-prepare-pnpm.mjs";

/** Corepack whose `install` fails as often as `failures` says. */
function corepack(failures) {
  const calls = [];
  const pauses = [];
  return {
    calls,
    pauses,
    options: {
      run(subcommand) {
        calls.push(subcommand);
        return subcommand === "install" && failures-- > 0 ? "exit 1" : null;
      },
      sleep: async (milliseconds) => void pauses.push(milliseconds),
      log() {},
    },
  };
}

describe("the pinned pnpm of a CI job", () => {
  it("is downloaded once when the registry answers", async () => {
    const { calls, options, pauses } = corepack(0);
    await preparePnpm(options);
    expect(calls).toEqual(["enable", "install"]);
    expect(pauses).toEqual([]);
  });

  it("is asked for again, after a longer pause each time", async () => {
    const { calls, options, pauses } = corepack(3);
    await preparePnpm(options);
    expect(calls).toEqual(["enable", "install", "install", "install", "install"]);
    expect(pauses).toEqual([5_000, 20_000, 60_000]);
  });

  it("fails the job when the registry never answers", async () => {
    const { options } = corepack(Infinity);
    await expect(preparePnpm(options)).rejects.toThrow(
      "the pinned pnpm could not be downloaded in 4 attempts: exit 1",
    );
  });

  it("does not ask for a download that corepack can't keep", async () => {
    const calls = [];
    await expect(
      preparePnpm({ run: (subcommand) => (calls.push(subcommand), "exit 13") }),
    ).rejects.toThrow("corepack enable: exit 13");
    expect(calls).toEqual(["enable"]);
  });
});
