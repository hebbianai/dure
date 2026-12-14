import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, test, vi } from "vitest";
import { pinnedRustEnvironment } from "./pinned-rust-environment.mjs";

const homes = [];

afterEach(() => {
  for (const home of homes.splice(0)) fs.rmSync(home, { force: true, recursive: true });
});

function personHome({ cargo = true } = {}) {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "dure-pinned-rust-"));
  homes.push(home);
  if (cargo) fs.mkdirSync(path.join(home, ".cargo"));
  return home;
}

// rustup as it answers in a checkout whose rust-toolchain.toml pins 1.97.1.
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

describe("pinned Rust environment", () => {
  test("names the person's Rust homes and the pinned toolchain", () => {
    const home = personHome();
    const run = rustup(home);
    expect(pinnedRustEnvironment("/repo", { HOME: home, PATH: "/bin" }, run)).toEqual({
      RUSTUP_HOME: `${home}/.rustup`,
      CARGO_HOME: path.join(home, ".cargo"),
      RUSTUP_TOOLCHAIN: "1.97.1-x86_64-unknown-linux-gnu",
    });
    // rustup reads the pin from the checkout, with the person's environment.
    for (const [, , options] of run.mock.calls) {
      expect(options).toMatchObject({ cwd: "/repo", env: { HOME: home, PATH: "/bin" } });
    }
  });

  test("keeps what is already set, as in CI's test user", () => {
    const run = rustup(personHome());
    expect(
      pinnedRustEnvironment(
        "/repo",
        { CARGO_HOME: "/c", RUSTUP_HOME: "/r", RUSTUP_TOOLCHAIN: "stable" },
        run,
      ),
    ).toEqual({});
    expect(run).not.toHaveBeenCalled();
  });

  test("pins nothing it can't find", () => {
    const missing = vi.fn(() => ({ status: null, stdout: null, error: new Error("spawnSync rustup ENOENT") }));
    expect(pinnedRustEnvironment("/repo", { HOME: personHome({ cargo: false }) }, missing)).toEqual({});
  });
});
