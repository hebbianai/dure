import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, test, vi } from "vitest";
import { rustToolchainTestEnvironment } from "./rust-toolchain-test-environment.mjs";

const repositoryRoot = fileURLToPath(new URL("../..", import.meta.url));

// rustup as it answers in this checkout, whose rust-toolchain.toml pins 1.97.1.
function rustup(home) {
  return vi.fn((command, args) => {
    expect(command).toBe("rustup");
    const answers = {
      "show home": `${home}/.rustup\n`,
      "show active-toolchain": `1.97.1-x86_64-unknown-linux-gnu (overridden by '/repo/rust-toolchain.toml')\n`,
    };
    const stdout = answers[args.join(" ")];
    return stdout === undefined ? { status: 1, stdout: "" } : { status: 0, stdout };
  });
}

describe("Rust toolchain test environment", () => {
  test("names the person's Rust homes and the pinned toolchain", () => {
    const run = rustup("/home/person");
    const environment = { HOME: "/home/person", PATH: "/bin" };
    expect(rustToolchainTestEnvironment({ environment, run })).toEqual({
      RUSTUP_HOME: "/home/person/.rustup",
      CARGO_HOME: path.join("/home/person", ".cargo"),
      RUSTUP_TOOLCHAIN: "1.97.1-x86_64-unknown-linux-gnu",
    });
    // rustup reads the pin in this checkout, with the person's environment,
    // and shows what it installs.
    for (const [, , options] of run.mock.calls) {
      expect(options).toMatchObject({
        cwd: repositoryRoot,
        env: environment,
        stdio: ["ignore", "pipe", "inherit"],
      });
    }
  });

  test("keeps what is already set, as CI's test user exports it", () => {
    const run = rustup("/home/person");
    const environment = { CARGO_HOME: "/c", RUSTUP_HOME: "/r", RUSTUP_TOOLCHAIN: "stable" };
    expect(rustToolchainTestEnvironment({ environment, run })).toEqual(environment);
    expect(run).not.toHaveBeenCalled();
  });

  test("leaves out what rustup can't answer on a host without Rust", () => {
    const missing = vi.fn(() => ({ status: null, stdout: null, error: new Error("spawnSync rustup ENOENT") }));
    expect(rustToolchainTestEnvironment({ environment: { HOME: "/home/person" }, run: missing })).toEqual({
      CARGO_HOME: path.join("/home/person", ".cargo"),
    });
  });
});
