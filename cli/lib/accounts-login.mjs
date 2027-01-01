import { isUtf8 } from "node:buffer";
import { randomBytes } from "node:crypto";
import { once } from "node:events";
import fs from "node:fs";
import { basename, dirname, isAbsolute, join, relative, resolve, sep, win32 } from "node:path";
import { appRootDirectory, closeToOthers, createPrivateFolder, ownsEntry } from "./app-control-location.mjs";
import { ownerAbsent } from "./dure-cli-mutation-lock.mjs";
import { programCandidates, spawn } from "./program-launch.mjs";
import { tomlStatements } from "./toml-statements.mjs";

const STAGE = /^\.dure-codex-login-([1-9]\d{0,9})-[a-f0-9]{24}$/u;
const MIN_AGE_MS = 60 * 60 * 1000;
const PUT_FAILED = "Dure couldn't put the new login in place. An earlier login, if there was one, is unchanged. Sign in again.";
/** Why no sign-in starts in an account's folder, in words for the person. */
class NotClosed extends Error {}
const REMOVE = { recursive: true, force: true, maxRetries: 3, retryDelay: 50 };
const PRIVATE = { mode: 0o600, flag: "wx" };

// A killed CLI can leave Codex running. Keep the folder until both are gone.
function reap(home) {
  for (const name of fs.readdirSync(home)) {
    const match = STAGE.exec(name);
    if (!match || !ownerAbsent(Number(match[1]))) continue;
    const folder = join(home, name);
    try {
      const stat = fs.lstatSync(folder);
      // A container sharing this home may not see a recent host PID.
      if (!stat.isDirectory() || Date.now() - stat.mtimeMs < MIN_AGE_MS || !ownsEntry(folder, stat)) continue;
      const marker = join(folder, "child.pid");
      const child = fs.lstatSync(marker, { throwIfNoEntry: false });
      if (child) {
        if (!child.isFile() || child.size > 10) continue;
        const pid = fs.readFileSync(marker, "utf8");
        if (!/^[1-9]\d*$/u.test(pid) || !ownerAbsent(Number(pid))) continue;
      }
      fs.rmSync(folder, REMOVE);
    } catch {
      // A concurrent cleanup or an inaccessible folder needn't block sign-in.
    }
  }
}

// A Windows short name can survive path normalization. Compare file
// identities too, before reading or sharing any settings. Both must be
// bigint stats: Windows file IDs exceed JavaScript's exact integers.
function isLogin(stat, login) {
  return login && stat.dev === login.dev && stat.ino === login.ino;
}

function configuredStore(config, inputs) {
  const { tables } = tomlStatements(config?.toString() ?? "", value => inputs?.add(value));
  return tables[0].statements.find(({ path }) =>
    path.length === 1 && path[0] === "cli_auth_credentials_store")?.value;
}

// Read just the store from inherited settings. Never stage these files
// or collect inputs from them. System settings can belong to root.
function inheritedStore(path, existing) {
  try {
    const stat = fs.statSync(path, { throwIfNoEntry: false, bigint: true });
    if (!stat?.isFile() || isLogin(stat, existing)) return;
    const config = fs.readFileSync(path);
    if (!isUtf8(config)) return;
    const store = configuredStore(config);
    if (typeof store === "string") return store;
  } catch {
    // A missing or damaged inherited layer leaves the account as it was.
  }
}

function systemDirectory(env) {
  if (env.NODE_ENV === "test" && env.DURE_TEST_CODEX_SYSTEM_DIR) return env.DURE_TEST_CODEX_SYSTEM_DIR;
  return process.platform === "win32"
    ? join(env.ProgramData || env.PROGRAMDATA || "C:\\ProgramData", "OpenAI", "Codex") : "/etc/codex";
}

// Codex 0.180.0 applies a required store after merging all config layers.
// Only accounts add inherits ~/.codex/config.toml through the backend.
function loginSettings(home, existing, environment, errorOutput, platformHome) {
  const inputs = new Set([".env"]);
  const path = join(home, "config.toml");
  const system = systemDirectory(environment);
  let config;
  let store;
  try {
    // Never stage a user-created login link. Check its target's identity
    // too, so no settings path can read that login through another name.
    const login = existing?.isSymbolicLink()
      ? fs.statSync(join(home, "auth.json"), { throwIfNoEntry: false, bigint: true }) : existing;
    const stat = fs.statSync(path, { throwIfNoEntry: false, bigint: true });
    if (stat) {
      if (!stat.isFile() || isLogin(stat, login)) return;
      config = fs.readFileSync(path);
    }
    const account = configuredStore(config, inputs);
    store = inheritedStore(join(system, "requirements.toml"), login)
      ?? (process.platform === "win32" ? undefined : inheritedStore(join(system, "managed_config.toml"), login))
      ?? account
      ?? (platformHome ? inheritedStore(join(platformHome, ".codex", "config.toml"), login) : undefined)
      ?? inheritedStore(join(system, "config.toml"), login);
  } catch {
    // Let Codex read and diagnose a configuration we cannot interpret.
    return;
  }
  if (store === undefined || store === "file") return existing?.isSymbolicLink() ? undefined : { config, inputs };
  // Auto reads the keyring first even when a file exists. Other stores
  // may also depend on the home path, but say nothing about the keyring.
  const name = process.platform === "darwin" ? "Keychain" :
    process.platform === "win32" ? "Windows Credential Manager" : "the system keyring";
  if (store === "keyring") errorOutput?.(`Codex keeps this login in ${name}. If you start signing in again and don't finish, the account is signed out.`);
  if (store === "auto") errorOutput?.(`Codex may keep this login in ${name}. If you start signing in again and don't finish, the account may be signed out.`);
}

/** A named, local accounts add can replace a login before the backend's
 * first reply. A new folder has no previous sign-in to lose. */
export function warnBeforeCodexAdd(home, { environment, errorOutput, homeDirectory }) {
  let existing;
  try {
    if (!fs.lstatSync(home, { throwIfNoEntry: false })?.isDirectory()) return;
    existing = fs.lstatSync(join(home, "auth.json"), { throwIfNoEntry: false, bigint: true });
  } catch {
    // The backend decides whether this folder is usable.
    return;
  }
  loginSettings(home, existing, environment, errorOutput, homeDirectory);
}

// A string anywhere in the config may name an input. Never expose a
// directory or a login (including aliases). The name must be inside the real
// home, but the file may be a link out of it, as dotfile managers make them.
function linkInput(home, folder, input, existing) {
  const parts = input.split(/[\\/]/u);
  if (parts[0] === ".") parts.shift();
  if (!parts.length || parts.some(part => !part || part === "." || part === ".." ||
    /^(auth\.json|config\.toml|child\.pid)$/iu.test(part) || STAGE.test(part) ||
    (process.platform === "win32" && /:|[. ]$/u.test(part)))) return;
  try {
    const source = fs.realpathSync.native(join(home, ...parts));
    if (basename(source).toLowerCase() === "auth.json" || source.split(sep).some(part => STAGE.test(part))) return;
    const stat = fs.statSync(source, { bigint: true });
    if (!stat.isFile() || isLogin(stat, existing)) return;
    const target = join(folder, ...parts);
    fs.mkdirSync(dirname(target), { recursive: true, mode: 0o700 });
    if (process.platform === "win32") fs.copyFileSync(source, target, fs.constants.COPYFILE_EXCL);
    else fs.symlinkSync(source, target);
  } catch {
    // Optional or unavailable inputs are for Codex to diagnose.
  }
}

function startCodex(args, env) {
  const options = { env, stdio: "inherit" };
  try {
    return spawn("codex", args, options);
  } catch (error) {
    // npm on Windows may install only a codex.cmd shim. Run its Node
    // entry point directly, keeping command arguments out of cmd.exe.
    if (process.platform === "win32" && error.code === "ENOENT") {
      for (const path of programCandidates("codex.exe", { env })) {
        const bin = dirname(path);
        const script = join(bin, "node_modules/@openai/codex/bin/codex.js");
        const shim = join(bin, "codex.cmd");
        if (!fs.existsSync(shim)) continue;
        if (fs.existsSync(script)) return spawn(process.execPath, [script, ...args], options);
        // pnpm and other layouts only expose the batch launcher. Pass its
        // absolute path as data. The arguments are fixed login flags.
        const cmd = win32.join(env.SystemRoot || "C:\\Windows", "System32", "cmd.exe");
        return spawn(cmd, ["/D", "/V:OFF", "/S", "/C", `""%DURE_CODEX_CMD%" ${args.join(" ")}"`], {
          ...options, env: { ...env, DURE_CODEX_CMD: shim }, windowsVerbatimArguments: true,
        });
      }
    }
    throw error;
  }
}

function syncLogin(path) {
  const stat = fs.lstatSync(path, { throwIfNoEntry: false });
  if (!stat) return false;
  if (!stat.isFile() || !stat.size || stat.nlink !== 1) throw new Error("Invalid login file.");
  const fd = fs.openSync(path, fs.constants.O_RDWR | fs.constants.O_NOFOLLOW);
  try {
    if (process.platform !== "win32") fs.fchmodSync(fd, 0o600);
    fs.fsyncSync(fd);
    return true;
  } finally {
    fs.closeSync(fd);
  }
}

// Windows may deny replacement while an agent has the file open. Never
// unlink the destination, even briefly. Keep listening for cancellation.
async function publish(folder, auth, canceled, sleep, errorOutput) {
  const next = join(folder, "auth.json");
  if (!syncLogin(next)) {
    errorOutput("Codex finished without a login file. If your system uses the keyring, run codex login directly in the original CODEX_HOME.");
    return false;
  }
  for (let attempt = 0; !canceled(); attempt++) {
    if (fs.lstatSync(auth, { throwIfNoEntry: false })?.isSymbolicLink()) throw new Error(PUT_FAILED);
    try {
      fs.renameSync(next, auth);
      return true;
    } catch (error) {
      if (attempt >= 5 || !["EBUSY", "EPERM", "EACCES"].includes(error.code)) throw error;
      await sleep(100);
    }
  }
  return false;
}

/** The settings of Codex's that can start programs: `CODEX_FILES` of the
 * backend's `kept_settings.rs`, which a test compares. */
export const CODEX_SETTINGS = ["config.toml", "hooks.json"];

/** Closes what an account on Windows uses to other accounts, or throws. */
function closeAccount(places) {
  for (const [path, how] of places) {
    if (!fs.existsSync(path)) continue;
    const stands = closeToOthers(path, how);
    if (stands === "changeable") {
      throw new NotClosed(`Other accounts on this computer may change ${path}, so Dure didn't start the sign-in. ` +
        "Take their access away under its Properties, Security. Check the settings there for anything you didn't " +
        "add, then run the command again.");
    }
    if (stands !== "closed") {
      throw new NotClosed(`Dure couldn't make sure that only you can open ${path}, so it didn't start the ` +
        "sign-in. Try again. If it stays so, look under its Properties, Security.");
    }
  }
}

/**
 * Makes `home` when it is missing, and answers whether it did. On Windows a
 * mode closes nothing, so an account's folder in Dure's gets a closed list. What
 * is there already is closed as a start on the account closes it, and refused
 * where other accounts may change what the account uses: settings of theirs
 * would decide where the sign-in goes.
 */
function makeHome(home, environment, homeDirectory) {
  const dure = resolve(appRootDirectory(environment, homeDirectory));
  const accounts = join(dure, "accounts");
  const place = relative(accounts, home);
  if (process.platform === "win32" && place && !/^\.\.(?:[\\/]|$)/u.test(place) && !isAbsolute(place)) {
    closeAccount([
      [dure, { readable: true }], [join(homeDirectory, ".codex"), { readable: true }],
      // Closing a folder ends the access a file brought along from another one,
      // so what lies in it is judged first.
      [accounts, { readable: true }], [home, { readable: true }],
      ...CODEX_SETTINGS.map((name) => [join(home, name), { file: true, readable: true }]),
      [join(home, "auth.json"), { file: true }], [home],
    ]);
    if (fs.existsSync(home)) return false;
    createPrivateFolder(home);
    return true;
  }
  return fs.mkdirSync(home, { recursive: true, mode: 0o700 }) !== undefined;
}

export async function loginCodex({ deviceAuth }, { environment, homeDirectory, errorOutput, onInterrupt, sleep }) {
  const home = resolve(environment.CODEX_HOME || join(homeDirectory, ".codex"));
  const auth = join(home, "auth.json");
  const headless = !environment.DISPLAY && !environment.WAYLAND_DISPLAY && !environment.BROWSER &&
    (process.platform === "linux" || environment.SSH_CONNECTION);
  const args = deviceAuth || headless ? ["login", "--device-auth"] : ["login"];
  let folder;
  let child;
  let canceled = false;
  let timer;
  // A forced stop may kill only a launcher, leaving the real Codex alive.
  // Keep its private folder for age- and PID-checked recovery next time.
  let forced = false;
  const forceStop = () => { forced = child.kill("SIGKILL"); };
  const stop = onInterrupt((signal) => {
    if (canceled) return;
    canceled = true;
    if (!child) return;
    if (process.platform === "win32") forceStop();
    else if (child.kill(signal)) timer = setTimeout(forceStop, 1500).unref();
  }, { repeat: true });
  try {
    const created = makeHome(home, environment, homeDirectory);
    reap(home);
    const first = created || environment.DURE_CODEX_FIRST_LOGIN === "1";
    const existing = fs.lstatSync(auth, { throwIfNoEntry: false, bigint: true });
    const settings = loginSettings(home, existing, environment, first ? undefined : errorOutput);
    if (settings) {
      const stage = join(home, `.dure-codex-login-${process.pid}-${randomBytes(12).toString("hex")}`);
      createPrivateFolder(stage);
      folder = stage;
      if (settings.config) fs.writeFileSync(join(folder, "config.toml"), settings.config, PRIVATE);
      const root = fs.realpathSync.native(home);
      for (const input of settings.inputs) linkInput(root, folder, input, existing);
    }
    child = startCodex(args, { ...environment, CODEX_HOME: folder ?? home });
    const closed = once(child, "close");
    if (folder && child.pid) {
      try {
        fs.writeFileSync(join(folder, "child.pid"), String(child.pid), PRIVATE);
      } catch (error) {
        forceStop();
        await closed;
        throw error;
      }
    }
    const [code] = await closed;
    clearTimeout(timer);
    if (canceled || code !== 0) return false;
    return !folder || await publish(folder, auth, () => canceled, sleep, errorOutput);
  } catch (error) {
    errorOutput(error instanceof NotClosed ? error.message
      : folder && child?.pid ? PUT_FAILED
      : "Could not start Codex sign-in. Check that Codex is installed and the folder is accessible.");
    return false;
  } finally {
    clearTimeout(timer);
    if (folder && !forced) {
      try {
        fs.rmSync(folder, REMOVE);
      } catch {
        errorOutput("Could not remove the temporary Codex folder. Dure will try again at the next sign-in.");
      }
    }
    stop();
  }
}
