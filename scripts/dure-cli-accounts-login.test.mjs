import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { once } from "node:events";
import fs from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { afterEach, test, vi } from "vitest";
import { ACCOUNTS_HELP, parseAccountsCommand, runAccountsCommand } from "../cli/lib/accounts-command.mjs";
import { scriptTestEnvironment } from "./lib/script-test-environment.mjs";

const roots = [];
afterEach(() => {
  vi.restoreAllMocks();
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});

const cli = [resolve("cli/dure.mjs"), "accounts", "login", "codex"];
const stage = /^\.dure-codex-login-[1-9]\d*-[a-f0-9]{24}$/u;
const posix = test.skipIf(process.platform === "win32");

function fixture(account = true) {
  const root = fs.mkdtempSync(join(tmpdir(), "dure login 'test' "));
  roots.push(root);
  const home = join(root, account ? ".dure/accounts/codex-work" : ".codex");
  fs.mkdirSync(home, { recursive: true, mode: 0o700 });
  const env = scriptTestEnvironment({
    HOME: root, DURE_HOME: join(root, ".dure"), HMUX_DISCOVERY_ROOT: join(root, "hmux"),
    CODEX_HOME: account ? home : undefined, DISPLAY: ":1", PATH: root + ":" + dirname(process.execPath),
  });
  const auth = join(home, "auth.json");
  const old = randomBytes(32);
  fs.writeFileSync(auth, old, { mode: 0o600 });
  // Model the destructive first step. Even a late success after a signal must lose.
  fs.writeFileSync(join(root, "codex"), `#!/usr/bin/env node
const fs = require("node:fs");
const { CODEX_HOME: dir, HOME, END } = process.env;
const auth = dir + "/auth.json";
if (END !== "direct") fs.rmSync(auth, { force: true });
const settings = ["config.toml", ".env"].every(name => !fs.existsSync(HOME + "/"+name) ||
  fs.readFileSync(dir + "/" + name).equals(fs.readFileSync(HOME + "/" + name)));
fs.writeFileSync(HOME + "/call", JSON.stringify({ dir, args: process.argv.slice(2),
  settings, mode: fs.statSync(dir).mode & 0o777 }));
if (END === "link") fs.symlinkSync(HOME + "/call", auth);
if (END === "empty") fs.writeFileSync(auth, "");
if (["success", "wait", "fail", "failRename"].includes(END)) fs.writeFileSync(auth, require("node:crypto").randomBytes(45));
if (END === "wait") {
  for (const signal of ["SIGINT", "SIGHUP"]) process.on(signal, () => process.exit(0));
  setInterval(() => {}, 1000);
  console.log("ready");
}
if (END === "success") console.log(fs.readFileSync(0, "utf8"));
if (END === "fail") process.exit(1);
if (END === "crash") process.kill(process.pid, "SIGKILL");
`, { mode: 0o700 });
  const call = () => JSON.parse(fs.readFileSync(join(root, "call")));
  function check(success = false) {
    const { dir, mode, settings } = call();
    assert.equal(dirname(dir), home);
    assert.match(basename(dir), stage);
    assert.equal(mode, 0o700);
    assert.equal(settings, true);
    assert.equal(fs.existsSync(dir), false);
    if (success) {
      assert.equal(fs.statSync(auth).size, 45);
      assert.equal(fs.statSync(auth).mode & 0o777, 0o600);
    } else assert.ok(fs.readFileSync(auth).equals(old));
  }
  const run = (END, ...args) => spawnSync(process.execPath, [...cli, ...args], {
    env: { ...env, END }, cwd: root, encoding: "utf8", input: "interactive", timeout: 10000,
  });
  return { root, home, env, auth, old, check, call, run };
}

test("accounts login is local, interactive and Codex only", () => {
  assert.match(ACCOUNTS_HELP, /dure accounts login codex \[--device-auth\]/u);
  for (const args of [[], ["claude"], ["codex", "--backend", "vm"], ["codex", "--json"],
    ["codex", "--device-auth", "extra"]]) assert.throws(() => parseAccountsCommand(["login", ...args]));
});

for (const account of [true, false]) {
  const target = account ? "account" : "default login";
  for (const signal of ["SIGINT", "SIGHUP"]) {
    posix(`${signal} keeps the ${target} intact even if Codex exits zero`, async () => {
      const f = fixture(account);
      const child = spawn(process.execPath, cli, { env: { ...f.env, END: "wait" }, cwd: f.root, timeout: 8000 });
      const exit = once(child, "exit");
      const ready = await Promise.race([once(child.stdout, "data").then(() => true), exit.then(() => false)]);
      assert.ok(ready);
      assert.ok(fs.readFileSync(f.auth).equals(f.old));
      child.kill(signal);
      assert.equal((await exit)[0], 2);
      f.check();
    });
  }

  for (const end of ["fail", "crash", "missing", "empty", "link", "success"]) {
    posix(`${target} with Codex result ${end} only replaces a login on success`, () => {
      const f = fixture(account);
      const result = f.run(end);
      assert.equal(result.status, end === "success" ? 0 : 2);
      if (end === "success") assert.match(result.stdout, /interactive/u);
      f.check(end === "success");
      assert.deepEqual(f.call().args, ["login"]);
    });
  }
}

for (const store of ["file", "auto"]) {
  posix(`${store} with a login keeps settings and supports device codes`, () => {
    const f = fixture();
    for (const [name, value] of [["config.toml", `"cli_auth_credentials_store" = '${store}' # here
[other]
cli_auth_credentials_store = "keyring"`], [".env", "HTTPS_PROXY=http://localhost:9000"]]) {
      fs.writeFileSync(join(f.home, name), value);
      fs.writeFileSync(join(f.root, name), value);
    }
    if (store === "auto") delete f.env.DISPLAY;
    const device = store === "file" || process.platform !== "linux" ? ["--device-auth"] : [];
    assert.equal(f.run("success", ...device).status, 0);
    f.check(true);
    assert.deepEqual(f.call().args, [...(store === "auto" ? ["-c", 'cli_auth_credentials_store="file"'] : []),
      "login", "--device-auth"]);
  });
}

for (const store of ["keyring", "auto", "symlink"]) {
  posix(`${store} without a movable login runs in the original folder`, () => {
    const f = fixture();
    if (store !== "keyring") fs.unlinkSync(f.auth);
    if (store === "symlink") fs.symlinkSync(join(f.root, "elsewhere"), f.auth);
    else fs.writeFileSync(join(f.home, "config.toml"), `cli_auth_credentials_store = "${store}"`);
    assert.equal(f.run("direct").status, 0);
    assert.equal(f.call().dir, f.home);
    assert.deepEqual(f.call().args, ["login"]);
    if (store === "symlink") assert.ok(fs.lstatSync(f.auth).isSymbolicLink());
  });
}

posix("only abandoned sign-in folders are removed", () => {
  const f = fixture();
  const name = (pid) => join(f.home, `.dure-codex-login-${pid}-${randomBytes(12).toString("hex")}`);
  const dead = spawnSync(process.execPath, ["-e", ""], { env: f.env }).pid;
  const stale = name(dead);
  const link = name(dead);
  const similar = stale + "-other";
  const unknown = name(9999999999);
  const live = name(process.pid);
  const orphan = name(dead);
  for (const path of [stale, similar, unknown, live, orphan]) fs.mkdirSync(path, { mode: 0o700 });
  fs.symlinkSync(similar, link);
  fs.writeFileSync(join(orphan, "child.pid"), String(process.pid));
  assert.equal(f.run("fail").status, 2);
  assert.equal(fs.existsSync(stale), false);
  for (const path of [link, similar, unknown, live, orphan]) assert.ok(fs.existsSync(path));
});

posix("a busy destination is retried after sync and never unlinked", async () => {
  const f = fixture();
  const errors = [];
  const sync = vi.spyOn(fs, "fsyncSync");
  const rename = vi.spyOn(fs, "renameSync").mockImplementation(() => {
    throw Object.assign(new Error(), { code: "EBUSY" });
  });
  assert.equal(await runAccountsCommand(["login", "codex"], {
    environment: { ...f.env, END: "failRename" }, homeDirectory: f.root, errorOutput: line => errors.push(line),
    sleep: async () => {},
  }), false);
  assert.ok(rename.mock.calls.length > 1);
  assert.ok(sync.mock.invocationCallOrder[0] < rename.mock.invocationCallOrder[0]);
  assert.ok(rename.mock.calls.every(([, to]) => to === f.auth));
  assert.match(errors.join(" "), /previous login is unchanged/u);
  f.check();
});

posix("a failed sync never moves the new file", async () => {
  const f = fixture();
  const rename = vi.spyOn(fs, "renameSync");
  vi.spyOn(fs, "fsyncSync").mockImplementation(() => { throw new Error(); });
  assert.equal(await runAccountsCommand(["login", "codex"], {
    environment: { ...f.env, END: "failRename" }, homeDirectory: f.root, errorOutput: () => {},
  }), false);
  assert.equal(rename.mock.calls.length, 0);
  f.check();
});

posix("a missing Codex executable names the program and removes the private folder", () => {
  const f = fixture();
  fs.unlinkSync(join(f.root, "codex"));
  f.env.PATH = f.root;
  const result = f.run("missing");
  assert.equal(result.status, 2);
  assert.match(result.stderr, /start Codex/u);
  assert.ok(fs.readFileSync(f.auth).equals(f.old));
  assert.ok(!fs.readdirSync(f.home).some(name => stage.test(name)));
});
