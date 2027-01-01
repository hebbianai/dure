import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { EventEmitter, once } from "node:events";
import fs from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { afterEach, test, vi } from "vitest";
import * as location from "../cli/lib/app-control-location.mjs";
import * as programs from "../cli/lib/program-launch.mjs";
import { ACCOUNTS_HELP, parseAccountsCommand, runAccountsCommand } from "../cli/lib/accounts-command.mjs";
import { CODEX_SETTINGS } from "../cli/lib/accounts-login.mjs";
import { scriptTestEnvironment } from "./lib/script-test-environment.mjs";

const roots = [];
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});

const cli = [resolve("cli/dure.mjs"), "accounts", "login", "codex"];
const putFailed = "Dure couldn't put the new login in place. An earlier login, if there was one, is unchanged. Sign in again.";
const stage = /^\.dure-codex-login-[1-9]\d*-[a-f0-9]{24}$/u;
const posix = test.skipIf(process.platform === "win32");

function fixture(account = true) {
  const root = fs.mkdtempSync(join(tmpdir(), "dure login 'test' "));
  roots.push(root);
  const home = join(root, account ? ".dure/accounts/codex-work" : ".codex");
  fs.mkdirSync(home, { recursive: true, mode: 0o700 });
  const env = scriptTestEnvironment({
    NODE_ENV: "test", DURE_TEST_CODEX_SYSTEM_DIR: join(root, "etc/codex"),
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
if (END === "no-file" || process.env.TRACE_START) console.error("started");
if (END === "broken") {
  console.error("Codex found invalid TOML");
  process.exit(1);
}
if (END !== "direct") fs.rmSync(auth, { force: true });
const settings = ["config.toml", ".env"].every(name => !fs.existsSync(HOME + "/"+name) ||
  fs.readFileSync(dir + "/" + name).equals(fs.readFileSync(HOME + "/" + name)));
fs.writeFileSync(HOME + "/call", JSON.stringify({ dir, args: process.argv.slice(2),
  linked: (process.env.INPUTS || "").split("|").filter(Boolean).filter(name =>
    fs.lstatSync(dir + "/" + name, { throwIfNoEntry: false })?.isSymbolicLink() &&
    fs.realpathSync(dir + "/" + name) === fs.realpathSync(process.env.SOURCE + "/" + name)),
  exposed: (process.env.EXCLUDE || "").split("|").filter(Boolean).filter(name => fs.existsSync(dir + "/" + name)),
  settings, mode: fs.statSync(dir).mode & 0o777 }));
if (END === "link") fs.symlinkSync(HOME + "/call", auth);
if (END === "empty") fs.writeFileSync(auth, "");
if (["success", "wait", "fail", "failRename"].includes(END)) fs.writeFileSync(auth, require("node:crypto").randomBytes(45));
if (END === "changed") {
  fs.symlinkSync(HOME + "/call", process.env.DEST);
  fs.writeFileSync(auth, require("node:crypto").randomBytes(45));
}
if (END === "slow" || END === "wrapper") {
  process.on("SIGINT", () => {
    console.log("interrupted");
    if (END === "slow") setTimeout(() => process.exit(0), 400);
  });
  if (END === "wrapper") {
    const code = 'setTimeout(() => { require("node:fs").writeFileSync(process.env.HOME + "/alive", String(require("node:fs").existsSync(process.env.CODEX_HOME))); }, 2000)';
    require("node:child_process").spawn(process.execPath, ["-e", code], { stdio: "ignore" });
  }
  console.log("ready");
  setInterval(() => {}, 1000);
}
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
    env: { ...env, END }, cwd: root, encoding: "utf8", input: "interactive",
    // PowerShell says who may open a folder, and its first start on a computer can take 16 seconds.
    timeout: process.platform === "win32" ? 60_000 : 10_000,
  });
  return { root, home, env, auth, old, check, call, run };
}

const storeName = process.platform === "darwin" ? "Keychain" : "the system keyring";
const warnings = {
  keyring: `Codex keeps this login in ${storeName}. If you start signing in again and don't finish, the account is signed out.`,
  auto: `Codex may keep this login in ${storeName}. If you start signing in again and don't finish, the account may be signed out.`,
};
const setting = (store) => `cli_auth_credentials_store = "${store}"`;

for (const account of ["file", "auto", "keyring", undefined]) {
  for (const system of ["file", "auto", "keyring", undefined]) {
    posix(`account ${account} over system ${system} warns before launch and checks the result`, () => {
      const f = fixture();
      fs.unlinkSync(f.auth);
      const etc = f.env.DURE_TEST_CODEX_SYSTEM_DIR;
      fs.mkdirSync(etc, { recursive: true });
      if (account) fs.writeFileSync(join(f.home, "config.toml"), setting(account));
      if (system) fs.writeFileSync(join(etc, "config.toml"), setting(system));
      const warning = warnings[account ?? system];
      const result = f.run("no-file");
      assert.equal(result.status, warning ? 0 : 2);
      assert.equal(result.stdout, "");
      if (warning) assert.equal(result.stderr, `${warning}\nstarted\n`);
      else assert.match(result.stderr, /^started\nCodex finished without a login file/u);
    });
  }
}

for (const [required, system, account, managed, expected] of [
  ["file", "keyring", undefined, undefined, "file"],
  ["keyring", "file", "file", undefined, "keyring"],
  ["auto", "file", undefined, "file", "auto"],
  ["file", "auto", undefined, "keyring", "file"],
  ["broken", "keyring", undefined, undefined, "keyring"],
]) {
  posix(`required ${required} over system ${system}, account ${account}, managed ${managed}`, () => {
    const f = fixture();
    const etc = f.env.DURE_TEST_CODEX_SYSTEM_DIR;
    fs.mkdirSync(etc, { recursive: true });
    fs.writeFileSync(join(etc, "config.toml"), setting(system));
    if (account) fs.writeFileSync(join(f.home, "config.toml"), setting(account));
    if (managed) fs.writeFileSync(join(etc, "managed_config.toml"), setting(managed));
    fs.writeFileSync(join(etc, "requirements.toml"), required === "broken" ? setting("file") + "\n[" : setting(required));
    const result = f.run("no-file");
    if (expected === "file") {
      assert.equal(result.status, 2);
      assert.match(result.stderr, /^started\nCodex finished without a login file/u);
      f.check();
    } else {
      assert.equal(result.status, 0);
      assert.equal(result.stderr, warnings[expected] + "\nstarted\n");
      assert.equal(f.call().dir, f.home);
    }
  });
}

posix("managed settings win, and a failed direct login still exits 2", () => {
  const f = fixture();
  const etc = f.env.DURE_TEST_CODEX_SYSTEM_DIR;
  fs.mkdirSync(etc, { recursive: true });
  fs.writeFileSync(join(etc, "managed_config.toml"), setting("auto"));
  fs.writeFileSync(join(f.home, "config.toml"), setting("file"));
  const result = f.run("fail");
  assert.equal(result.stderr, warnings.auto + "\n");
  assert.equal(result.status, 2);
  assert.equal(f.call().dir, f.home);
});

posix("a linked login still stays in place and warns when the store is auto", () => {
  const f = fixture();
  fs.unlinkSync(f.auth);
  fs.symlinkSync(join(f.root, "elsewhere"), f.auth);
  fs.writeFileSync(join(f.home, "config.toml"), setting("auto"));
  f.env.TRACE_START = "1";
  const result = f.run("direct");
  assert.equal(result.status, 0);
  assert.equal(result.stderr, warnings.auto + "\nstarted\n");
  assert.ok(fs.lstatSync(f.auth).isSymbolicLink());
  assert.equal(f.call().dir, f.home);
});

posix("invalid UTF-8 in the system file does not disable file protection", () => {
  const f = fixture();
  const etc = f.env.DURE_TEST_CODEX_SYSTEM_DIR;
  fs.mkdirSync(etc, { recursive: true });
  fs.writeFileSync(join(etc, "config.toml"), Buffer.concat([Buffer.from(setting("auto") + " # "), Buffer.from([255])]));
  const result = f.run("no-file");
  assert.equal(result.status, 2);
  assert.match(result.stderr, /^started\nCodex finished without a login file/u);
  f.check();
});

posix("damaged system settings do not disable file protection", () => {
  const f = fixture();
  const etc = f.env.DURE_TEST_CODEX_SYSTEM_DIR;
  fs.mkdirSync(etc, { recursive: true });
  fs.writeFileSync(join(etc, "config.toml"), setting("keyring") + "\n[");
  assert.equal(f.run("no-file").status, 2);
  f.check();
});

posix("a first sign-in in a folder the desktop just prepared needs no warning", () => {
  const f = fixture();
  fs.unlinkSync(f.auth);
  fs.writeFileSync(join(f.home, "config.toml"), setting("keyring"));
  f.env.DURE_CODEX_FIRST_LOGIN = "1";
  const result = f.run("no-file");
  assert.equal(result.status, 0);
  assert.equal(result.stderr, "started\n");
});

posix("a newly created home has nothing to lose", () => {
  const f = fixture();
  f.env.CODEX_HOME = join(f.root, "new");
  const etc = f.env.DURE_TEST_CODEX_SYSTEM_DIR;
  fs.mkdirSync(etc, { recursive: true });
  fs.writeFileSync(join(etc, "config.toml"), setting("keyring"));
  const result = f.run("no-file");
  assert.equal(result.status, 0);
  assert.equal(result.stderr, "started\n");
});

test.skipIf(process.platform !== "win32")("no sign-in starts on what others may change, and what they can read is closed", () => {
  const f = fixture();
  // Where Windows says the home folder is, and so the .codex in it.
  f.env.USERPROFILE = f.root;
  const dure = join(f.root, ".dure");
  const own = join(f.root, ".codex");
  fs.mkdirSync(own, { recursive: true });
  fs.writeFileSync(join(f.home, "config.toml"), "");
  const icacls = (path, ...args) => {
    const ran = spawnSync(join(process.env.SystemRoot, "System32", "icacls.exe"), [path, ...args], { encoding: "utf8" });
    assert.equal(ran.status, 0, ran.stderr);
    return ran.stdout;
  };
  for (const [path, inside] of [[dure, "(OI)(CI)"], [own, "(OI)(CI)"], [f.home, "(OI)(CI)"], [f.auth, ""], [join(f.home, "config.toml"), ""]]) {
    icacls(path, "/grant", `*S-1-1-0:${inside}M`);
    const refused = f.run("success");
    assert.equal(refused.status, 2);
    assert.ok(refused.stderr.startsWith(`Other accounts on this computer may change ${path}, so Dure`), refused.stderr);
    icacls(path, "/remove:g", "*S-1-1-0");
  }
  // A file moved in keeps what its old folder gave others until this folder's list changes.
  icacls(f.home, "/grant", "*S-1-1-0:(OI)(CI)R");
  const shared = join(f.root, "shared");
  fs.mkdirSync(shared);
  icacls(shared, "/grant", "*S-1-1-0:(OI)(CI)M");
  for (const name of ["config.toml", "hooks.json"]) {
    fs.writeFileSync(join(shared, name), "");
    fs.rmSync(join(f.home, name), { force: true });
    fs.renameSync(join(shared, name), join(f.home, name));
    for (let again = 0; again < 2; again++) {
      assert.match(f.run("success").stderr, /^Other accounts on this computer may change/u, name);
    }
    fs.rmSync(join(f.home, name));
  }
  fs.writeFileSync(join(f.home, "config.toml"), "");
  // No folder is made for a new account where others may put theirs.
  const accounts = dirname(f.home);
  icacls(accounts, "/grant", "*S-1-1-0:(OI)(CI)M");
  const work = f.env.CODEX_HOME;
  f.env.CODEX_HOME = join(accounts, "codex-new");
  assert.match(f.run("success").stderr, /^Other accounts on this computer may change/u);
  assert.ok(!fs.existsSync(f.env.CODEX_HOME));
  f.env.CODEX_HOME = work;
  icacls(accounts, "/remove:g", "*S-1-1-0");
  icacls(f.home, "/grant", "*S-1-1-0:(OI)(CI)R");
  icacls(f.auth, "/grant", "*S-1-1-0:R");
  assert.doesNotMatch(f.run("success").stderr, /Other accounts|make sure/u);
  for (const path of [f.home, f.auth]) assert.doesNotMatch(icacls(path), /Everyone/u);
}, 240_000);

test("the command line judges the same settings files of Codex's as the backend", () => {
  const source = fs.readFileSync(new URL("../crates/dure-app/provider-profile/src/kept_settings.rs", import.meta.url), "utf8");
  const files = /CODEX_FILES: [^=]*= &\[(.*?)\n\];/su.exec(source)[1];
  assert.deepEqual([...files.matchAll(/name: "([^"]+)"/gu)].map(([, name]) => name).sort(), [...CODEX_SETTINGS].sort());
});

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
      if (end === "missing") assert.match(result.stderr, /keyring.*codex login/u);
      if (end === "empty" || end === "link") assert.equal(result.stderr.trim(), putFailed);
      f.check(end === "success");
      assert.deepEqual(f.call().args, ["login"]);
    });
  }
}

test("help distinguishes protected file storage from every direct store", () => {
  assert.match(ACCOUNTS_HELP, /cli_auth_credentials_store.*"file".*unset/u);
  assert.match(ACCOUNTS_HELP, /auto.*keyring.*other/u);
});

for (const store of ["file", "unset"]) {
  posix(`${store} with a login keeps settings and supports device codes`, () => {
    const f = fixture();
    for (const [name, value] of [["config.toml", `${store === "unset" ? "" : `"cli_auth_credentials_store" = '${store}'`} # here
[other]
cli_auth_credentials_store = "keyring"`], [".env", "HTTPS_PROXY=http://localhost:9000"]]) {
      fs.writeFileSync(join(f.home, name), value);
      fs.writeFileSync(join(f.root, name), value);
    }
    if (store === "unset") delete f.env.DISPLAY;
    const device = store === "file" || process.platform !== "linux" ? ["--device-auth"] : [];
    assert.equal(f.run("success", ...device).status, 0);
    f.check(true);
    assert.deepEqual(f.call().args, ["login", "--device-auth"]);
  });
}

for (const store of ["auto", "keyring", "ephemeral", "future-store"]) {
  posix(`${store} signs in directly even with an existing file`, () => {
    const f = fixture();
    fs.writeFileSync(join(f.home, "config.toml"), `cli_auth_credentials_store = "${store}"`);
    assert.equal(f.run("direct").status, 0);
    assert.equal(f.call().dir, f.home);
    assert.deepEqual(f.call().args, ["login"]);
    assert.ok(fs.readFileSync(f.auth).equals(f.old));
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
  const fresh = name(dead);
  const link = name(dead);
  const similar = stale + "-other";
  const unknown = name(9999999999);
  const live = name(process.pid);
  const orphan = name(dead);
  for (const path of [stale, similar, unknown, live, orphan]) fs.mkdirSync(path, { mode: 0o700 });
  fs.symlinkSync(similar, link);
  fs.writeFileSync(join(orphan, "child.pid"), String(process.pid));
  const past = new Date(Date.now() - 3_601_000);
  for (const path of [stale, similar, unknown, live, orphan]) fs.utimesSync(path, past, past);
  fs.mkdirSync(fresh, { mode: 0o700 });
  assert.equal(f.run("fail").status, 2);
  assert.equal(fs.existsSync(stale), false);
  for (const path of [fresh, link, similar, unknown, live, orphan]) assert.ok(fs.existsSync(path));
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
  assert.deepEqual(errors, [putFailed]);
  f.check();
});

posix("a failed sync never moves the new file", async () => {
  const f = fixture();
  const errors = [];
  const rename = vi.spyOn(fs, "renameSync");
  vi.spyOn(fs, "fsyncSync").mockImplementation(() => { throw new Error(); });
  assert.equal(await runAccountsCommand(["login", "codex"], {
    environment: { ...f.env, END: "failRename" }, homeDirectory: f.root, errorOutput: line => errors.push(line),
  }), false);
  assert.deepEqual(errors, [putFailed]);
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

posix("links only individual relative settings files, including nested values and .env", () => {
  const f = fixture(false);
  fs.mkdirSync(join(f.home, "sub"));
  const inputs = [".env", "instructions", "sub/catalog.json", "sub/cert.pem", "via-link"];
  for (const input of inputs.slice(0, -1)) fs.writeFileSync(join(f.home, input), "");
  fs.symlinkSync("instructions", join(f.home, "via-link"));
  fs.symlinkSync("auth.json", join(f.home, "alias"));
  fs.linkSync(f.auth, join(f.home, "hard"));
  fs.writeFileSync(join(f.root, "external"), "");
  // A dotfile manager keeps the file elsewhere and links it here.
  fs.symlinkSync(join(f.root, "external"), join(f.home, "dotfile"));
  inputs.push("dotfile");
  fs.mkdirSync(join(f.root, "other"));
  fs.writeFileSync(join(f.root, "other/auth.json"), "");
  fs.symlinkSync(join(f.root, "other/auth.json"), join(f.home, "other-login"));
  fs.writeFileSync(join(f.home, "sub/private"), "");
  fs.writeFileSync(join(f.home, "config.toml"), `
model_instructions_file = "./instructions"
model_catalog_json = "sub/catalog.json"
[network]
tls = { files = ["sub/cert.pem", "via-link", "dotfile"] }
omit = ["auth.json", "alias", "hard", "other-login", "sub", "../external", "sub/../hard", "auth.json/input"]
`);
  Object.assign(f.env, { INPUTS: inputs.join("|"), SOURCE: f.home, EXCLUDE: "alias|hard|other-login|sub/private|external" });
  assert.equal(f.run("fail").status, 2);
  assert.deepEqual(f.call().linked, inputs);
  assert.deepEqual(f.call().exposed, []);
  f.check();
});

posix("never links the login as .env and a failed settings link does not block Codex", async () => {
  const f = fixture();
  fs.symlinkSync("auth.json", join(f.home, ".env"));
  fs.writeFileSync(join(f.home, "config.toml"), 'model_instructions_file = "instructions"');
  fs.writeFileSync(join(f.home, "instructions"), "");
  const symlink = vi.spyOn(fs, "symlinkSync").mockImplementation(() => { throw new Error(); });
  assert.equal(await runAccountsCommand(["login", "codex"], {
    environment: { ...f.env, END: "failRename", EXCLUDE: ".env|instructions" }, homeDirectory: f.root,
  }), true);
  assert.deepEqual(symlink.mock.calls.map(([path]) => basename(path)), ["instructions"]);
  assert.deepEqual(f.call().exposed, []);
  f.check(true);
});

posix("Codex explains a broken config itself", () => {
  const f = fixture();
  fs.writeFileSync(join(f.home, "config.toml"), "[broken");
  const result = f.run("broken");
  assert.equal(result.status, 2);
  assert.equal(result.stderr.trim(), "Codex found invalid TOML");
  assert.ok(fs.readFileSync(f.auth).equals(f.old));
});

posix("a link appearing at publication is preserved and explained", () => {
  const f = fixture();
  fs.unlinkSync(f.auth);
  f.env.DEST = f.auth;
  const result = f.run("changed");
  assert.equal(result.status, 2);
  assert.ok(fs.lstatSync(f.auth).isSymbolicLink());
  assert.equal(result.stderr.trim(), putFailed);
});

async function waitingLogin(f, end, whileWaiting = () => {}) {
  const child = spawn(process.execPath, cli, { env: { ...f.env, END: end }, cwd: f.root, timeout: 8000 });
  const exit = once(child, "exit");
  const line = () => Promise.race([once(child.stdout, "data").then(([data]) => data.toString().trim()), exit.then(() => "")]);
  assert.equal(await line(), "ready");
  const folder = f.call().dir;
  whileWaiting();
  const interrupted = line();
  child.kill("SIGINT");
  assert.equal(await interrupted, "interrupted");
  return { child, exit, folder };
}

posix("repeated Ctrl-C still cleans up after Codex exits", async () => {
  const f = fixture();
  const { child, exit } = await waitingLogin(f, "slow");
  child.kill("SIGINT");
  assert.deepEqual(await exit, [2, null]);
  f.check();
});

posix("a forced wrapper exit leaves its still-running provider's folder for recovery", async () => {
  const f = fixture();
  const { exit, folder } = await waitingLogin(f, "wrapper");
  assert.deepEqual(await exit, [2, null]);
  await vi.waitFor(() => assert.equal(fs.readFileSync(join(f.root, "alive"), "utf8"), "true"), { timeout: 1500 });
  assert.ok(fs.existsSync(folder));
  assert.ok(fs.readFileSync(f.auth).equals(f.old));
});

posix("canceling one of two simultaneous sign-ins leaves the other's new login alone", async () => {
  const f = fixture(false);
  let next;
  const { child, exit, folder } = await waitingLogin(f, "slow", () => { next = f.run("success"); });
  const separate = f.call().dir !== folder;
  child.kill("SIGINT");
  assert.deepEqual(await exit, [2, null]);
  assert.equal(next.status, 0);
  assert.ok(separate);
  assert.ok(!fs.existsSync(folder));
  f.check(true);
});

posix("Windows copies relative inputs without copying a second name for the login", async () => {
  const f = fixture(false);
  fs.writeFileSync(join(f.home, ".env"), "");
  fs.mkdirSync(join(f.home, "certs"));
  fs.writeFileSync(join(f.home, "certs", "ca.pem"), "");
  fs.writeFileSync(join(f.home, "config.toml"), 'files = ["certs/ca.pem", "AUTH~1.JSO"]');
  const alias = join(f.home, "AUTH~1.JSO");
  fs.symlinkSync(f.auth, alias);
  // Simulate a filesystem that reports a short name even after canonicalization.
  const real = fs.realpathSync.native;
  vi.spyOn(fs.realpathSync, "native").mockImplementation(path => path === alias ? alias : real(path));
  vi.spyOn(location, "createPrivateFolder").mockImplementation(dir => fs.mkdirSync(dir, { mode: 0o700 }));
  const copies = vi.spyOn(fs, "copyFileSync");
  vi.spyOn(programs, "spawn").mockImplementation((_program, args, options) => {
    vi.unstubAllGlobals();
    return spawn(join(f.root, "codex"), args, options);
  });
  vi.stubGlobal("process", Object.create(process, { platform: { value: "win32" } }));
  const ok = await runAccountsCommand(["login", "codex"], {
    environment: { ...f.env, END: "fail", EXCLUDE: "AUTH~1.JSO" }, homeDirectory: f.root, onInterrupt: () => () => {},
  });
  vi.unstubAllGlobals();
  assert.equal(ok, false);
  assert.deepEqual(copies.mock.calls.map(([path]) => basename(path)), [".env", "ca.pem"]);
  assert.deepEqual(f.call().exposed, []);
  f.check();
});

posix("Windows uses ProgramData, ignores legacy managed settings and names Credential Manager", async () => {
  const f = fixture();
  const dir = join(f.root, "OpenAI", "Codex");
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(join(dir, "config.toml"), setting("keyring"));
  fs.writeFileSync(join(dir, "managed_config.toml"), setting("file"));
  const events = [];
  vi.spyOn(programs, "spawn").mockImplementation(() => {
    events.push("started");
    const child = new EventEmitter();
    queueMicrotask(() => child.emit("close", 0));
    return child;
  });
  vi.spyOn(location, "closeToOthers").mockReturnValue("closed");
  vi.stubGlobal("process", Object.create(process, { platform: { value: "win32" } }));
  const ok = await runAccountsCommand(["login", "codex"], {
    environment: { ...f.env, NODE_ENV: undefined, ProgramData: f.root }, homeDirectory: f.root,
    onInterrupt: () => () => {}, errorOutput: line => events.push(line),
  });
  vi.unstubAllGlobals();
  assert.equal(ok, true);
  assert.deepEqual(events, [
    "Codex keeps this login in Windows Credential Manager. If you start signing in again and don't finish, the account is signed out.", "started",
  ]);
});

posix.each([
  ["changeable", ".dure", /^Other accounts on this computer may change .*\.dure, so Dure didn't start the sign-in\. Take their/u],
  ["changeable", "auth.json", /^Other accounts on this computer may change .*auth\.json, so Dure didn't start the sign-in\. Take their/u],
  ["changeable", "config.toml", /^Other accounts on this computer may change .*config\.toml, so Dure didn't start the sign-in\. Take their/u],
  ["changeable", ".codex", /^Other accounts on this computer may change .*\.codex, so Dure didn't start the sign-in\. Take their/u],
  ["unknown", "codex-work", /^Dure couldn't make sure that only you can open .*codex-work, so it didn't start the sign-in/u],
])("Windows starts no sign-in where the answer is %s for %s", async (stands, name, says) => {
  const f = fixture();
  fs.mkdirSync(join(f.root, ".codex"));
  for (const settings of ["config.toml", "hooks.json"]) fs.writeFileSync(join(f.home, settings), "");
  const asked = [];
  vi.spyOn(location, "closeToOthers").mockImplementation((path, { file = false, readable = false } = {}) => {
    asked.push([basename(path), file, readable]);
    return basename(path) === name ? stands : "closed";
  });
  const started = vi.spyOn(programs, "spawn");
  vi.stubGlobal("process", Object.create(process, { platform: { value: "win32" } }));
  const errors = [];
  const ok = await runAccountsCommand(["login", "codex"], {
    environment: { ...f.env, NODE_ENV: undefined }, homeDirectory: f.root,
    onInterrupt: () => () => {}, errorOutput: (line) => errors.push(line),
  });
  vi.unstubAllGlobals();
  assert.equal(ok, false);
  assert.equal(errors.length, 1);
  assert.match(errors[0], says);
  assert.equal(started.mock.calls.length, 0);
  if (name === "auth.json") {
    assert.deepEqual(asked, [[".dure", false, true], [".codex", false, true], ["accounts", false, true], ["codex-work", false, true],
      ["config.toml", true, true], ["hooks.json", true, true], ["auth.json", true, false]]);
  }
});

posix("Windows makes no folder for a new account where others may change the ones above it", async () => {
  const f = fixture();
  fs.rmSync(f.home, { recursive: true });
  vi.spyOn(location, "closeToOthers").mockImplementation((path) => basename(path) === "accounts" ? "changeable" : "closed");
  const started = vi.spyOn(programs, "spawn");
  vi.stubGlobal("process", Object.create(process, { platform: { value: "win32" } }));
  const errors = [];
  const ok = await runAccountsCommand(["login", "codex"], {
    environment: { ...f.env, NODE_ENV: undefined }, homeDirectory: f.root,
    onInterrupt: () => () => {}, errorOutput: (line) => errors.push(line),
  });
  vi.unstubAllGlobals();
  assert.equal(ok, false);
  // Making the folder first would end in another sentence here.
  assert.match(errors.join("\n"), /^Other accounts on this computer may change .*, so Dure didn't start the sign-in/u);
  assert.equal(fs.existsSync(f.home), false);
  assert.equal(started.mock.calls.length, 0);
});

posix("Windows runs an absolute non-npm codex.cmd shim with fixed device arguments", async () => {
  const f = fixture();
  fs.writeFileSync(join(f.home, "config.toml"), 'cli_auth_credentials_store = "keyring"');
  const bin = join(f.root, "pnpm %place% & bin");
  fs.mkdirSync(bin);
  fs.writeFileSync(join(bin, "codex.cmd"), "");
  vi.spyOn(programs, "programCandidates").mockReturnValue([join(bin, "codex.exe")]);
  const launch = vi.spyOn(programs, "spawn").mockImplementationOnce(() => {
    throw Object.assign(new Error(), { code: "ENOENT" });
  }).mockImplementationOnce(() => {
    const child = new EventEmitter();
    queueMicrotask(() => child.emit("close", 0));
    return child;
  });
  vi.spyOn(location, "closeToOthers").mockReturnValue("closed");
  vi.stubGlobal("process", Object.create(process, { platform: { value: "win32" } }));
  const ok = await runAccountsCommand(["login", "codex", "--device-auth"], {
    environment: f.env, homeDirectory: f.root, onInterrupt: () => () => {}, errorOutput: () => {},
  });
  vi.unstubAllGlobals();
  assert.equal(ok, true);
  const [program, args, options] = launch.mock.calls[1];
  assert.equal(program, "C:\\Windows\\System32\\cmd.exe");
  assert.deepEqual(args, ["/D", "/V:OFF", "/S", "/C", '""%DURE_CODEX_CMD%" login --device-auth"']);
  assert.equal(options.env.DURE_CODEX_CMD, join(bin, "codex.cmd"));
  assert.equal(options.windowsVerbatimArguments, true);
  assert.equal(options.stdio, "inherit");
});
