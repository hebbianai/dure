import { spawnSync } from "node:child_process";
import {
  chmodSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, symlinkSync, writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { backendIsGone } from "../cli/lib/backend-gone.mjs";
import { repinSshBackendProfile } from "../cli/lib/backend-profile-add.mjs";
import { sshBackendProfile } from "./lib/dure-cli-ssh-fixture.mjs";

const COMMAND = ".local/bin/dure-control-plane";
const PROGRAM = ".local/share/hebbian-ide-cli";
const RELEASE = `${PROGRAM}/versions/0.2.145+0123456789abcdef`;

const scratch = [];
afterEach(() => {
  for (const path of scratch.splice(0)) rmSync(path, { recursive: true, force: true });
});
function temporary(prefix) {
  const path = mkdtempSync(join(tmpdir(), prefix));
  scratch.push(path);
  return path;
}

/** A server's home as a set-up leaves it, with a control plane that only
 * exits, as a backend that doesn't answer does. */
function serverHome() {
  const home = temporary("dure-gone-home-");
  const file = (path, text = "", mode = 0o600) => {
    mkdirSync(dirname(join(home, path)), { recursive: true });
    writeFileSync(join(home, path), text, { mode });
  };
  file(`${RELEASE}/bin/dure-control-plane`, "#!/bin/sh\nexit 1\n", 0o700);
  symlinkSync(join(home, RELEASE), join(home, PROGRAM, "current"));
  mkdirSync(join(home, ".local/bin"), { recursive: true });
  symlinkSync(join(home, PROGRAM, "current/bin/dure-control-plane"), join(home, COMMAND));
  file(".dure/backend/control-plane.json", JSON.stringify({
    backendId: "dure-local", generation: `local-v1-${"a".repeat(32)}`, socketPath: "/run/dure.sock",
  }));
  const remove = (path) => rmSync(join(home, path), { recursive: true, force: true });
  return { home, file, remove };
}

/** Removes a backend as another computer does: what it runs goes, what it
 * kept stays. */
function removeBackend({ remove }) {
  remove(COMMAND);
  remove(PROGRAM);
}

/** An ssh to `home`: the command runs there in a real shell, as sshd has the
 * login shell run it. */
const sshTo = (home) => async (argv, input) => {
  const { status, stdout } = spawnSync("/bin/sh", ["-c", argv.at(-1)], {
    input, cwd: "/", env: { HOME: home, PATH: process.env.PATH },
  });
  return status === 0 ? { kind: "success", stdout } : { kind: "nonzero", code: status, stdout };
};
const runIn = (home) => (command, input) => sshTo(home)([command], input);

describe("whether a server has no Dure backend any more", () => {
  it("is certain once neither the command nor an active release is there, whatever else stayed", async () => {
    const server = serverHome();
    expect(await backendIsGone(runIn(server.home))).toBe(false);
    removeBackend(server);
    expect(await backendIsGone(runIn(server.home))).toBe(true);
    // A person may delete ~/.dure too, and unknown release folders may stay.
    server.remove(".dure");
    server.file(`${RELEASE}/notes.txt`);
    expect(await backendIsGone(runIn(server.home))).toBe(true);
  });

  it.each([
    ["the command's link dangles", ({ remove }) => remove(RELEASE)],
    ["only the command is gone", ({ remove }) => remove(COMMAND)],
    ["only the program files are gone", ({ remove }) => remove(PROGRAM)],
    ["the home isn't there", ({ home }) => rmSync(home, { recursive: true })],
  ])("isn't when %s", async (_what, change) => {
    const server = serverHome();
    change(server);
    expect(await backendIsGone(runIn(server.home))).toBe(false);
  });

  // A file's mode stops nobody who runs as root.
  it.skipIf(process.getuid?.() === 0).each([".local", ".local/bin", ".local/share", PROGRAM])(
    "isn't when %s can't be read",
    async (path) => {
      const server = serverHome();
      removeBackend(server);
      mkdirSync(join(server.home, PROGRAM), { recursive: true });
      chmodSync(join(server.home, path), 0);
      try {
        expect(await backendIsGone(runIn(server.home))).toBe(false);
      } finally {
        chmodSync(join(server.home, path), 0o700);
      }
    },
  );

  it.each([
    ["the connection failed", { kind: "nonzero", code: 255, stdout: Buffer.alloc(0) }],
    ["it took too long", { kind: "timeout", stdout: Buffer.from("backend=gone\n") }],
    ["it was cut short", { kind: "success", stdout: Buffer.from("backend=go") }],
    ["the login shell printed something else", { kind: "success", stdout: Buffer.from("Welcome\nbackend=gone\n") }],
  ])("isn't when %s", async (_what, exchange) => {
    expect(await backendIsGone(async () => exchange)).toBe(false);
  });
});

/** A computer whose profile `build` reaches the server. */
function computer() {
  const root = temporary("dure-gone-computer-");
  const knownHosts = join(root, "known_hosts");
  writeFileSync(knownHosts, "build.example.test ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIpinned\n", { mode: 0o600 });
  const profile = sshBackendProfile({
    id: "build", host: "build.example.test", backendId: "dure-local", generation: `local-v1-${"a".repeat(32)}`,
    capabilities: ["backend.transport.ssh_gateway"],
  });
  writeFileSync(join(root, "backend-profiles.json"), JSON.stringify({
    schemaVersion: 1, kind: "dure.backend_profiles", profiles: [{ ...profile, default: true }],
  }), { mode: 0o600 });
  writeFileSync(join(root, "backend-ssh-references.json"), JSON.stringify({
    schemaVersion: 1, kind: "dure.backend_ssh_references",
    references: [{ reference: "known-hosts-profile:build", kind: "known_hosts_file", path: knownHosts }],
  }), { mode: 0o600 });
  const files = () => readdirSync(root).sort().map((name) => [name, readFileSync(join(root, name), "utf8")]);
  const repin = (home, ifUpdated) => repinSshBackendProfile(
    { profileId: "build", ifUpdated }, { environment: { DURE_HOME: root }, sshExchange: sshTo(home) },
  );
  return { files, repin };
}

describe("dure backend repin where no backend answers", () => {
  it.each([true, false])("says Dure isn't installed there any more, and writes nothing (--if-updated: %s)", async (ifUpdated) => {
    const { files, repin } = computer();
    const before = files();
    const server = serverHome();
    removeBackend(server);
    // With the record its backend left, and without it.
    for (const left of [true, false]) {
      if (!left) server.remove(".dure");
      await expect(repin(server.home, ifUpdated)).rejects.toMatchObject({
        code: "backend_profiles_repin_gone",
        message: expect.stringMatching(/^Dure isn't installed on that host any more.*dure backend install/s),
      });
    }
    expect(files()).toEqual(before);
  });

  it("says only that none answered while Dure is installed there", async () => {
    await expect(computer().repin(serverHome().home, true)).rejects.toMatchObject({
      code: "backend_profiles_add_no_backend",
    });
  });
});
