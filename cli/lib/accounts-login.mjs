import { randomBytes } from "node:crypto";
import { once } from "node:events";
import fs from "node:fs";
import { dirname, join, resolve } from "node:path";
import { createPrivateFolder, ownsFolder } from "./app-control-location.mjs";
import { ownerAbsent } from "./dure-cli-mutation-lock.mjs";
import { programCandidates, spawn } from "./program-launch.mjs";
import { tomlStatements } from "./toml-statements.mjs";

const STAGE = /^\.dure-codex-login-([1-9]\d{0,9})-[a-f0-9]{24}$/u;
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
      if (!stat.isDirectory() || !ownsFolder(folder, stat)) continue;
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

function setting(home, name) {
  try {
    return fs.readFileSync(join(home, name));
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
    return undefined;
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
        if (fs.existsSync(join(bin, "codex.cmd")) && fs.existsSync(script)) {
          return spawn(process.execPath, [script, ...args], options);
        }
      }
    }
    throw error;
  }
}

function syncLogin(path) {
  const stat = fs.lstatSync(path);
  if (!stat.isFile() || !stat.size || stat.nlink !== 1) throw new Error("Invalid login file.");
  const fd = fs.openSync(path, fs.constants.O_RDWR | fs.constants.O_NOFOLLOW);
  try {
    if (process.platform !== "win32") fs.fchmodSync(fd, 0o600);
    fs.fsyncSync(fd);
  } finally {
    fs.closeSync(fd);
  }
}

// Windows may deny replacement while an agent has the file open. Never
// unlink the destination, even briefly. Keep listening for cancellation.
async function publish(folder, auth, canceled, sleep) {
  const next = join(folder, "auth.json");
  syncLogin(next);
  for (let attempt = 0; !canceled(); attempt++) {
    if (fs.lstatSync(auth, { throwIfNoEntry: false })?.isSymbolicLink()) return false;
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
  const stop = onInterrupt((signal) => {
    canceled = true;
    if (child?.kill(process.platform === "win32" ? "SIGTERM" : signal)) {
      timer = setTimeout(() => child.kill("SIGKILL"), 1500).unref();
    }
  });
  try {
    fs.mkdirSync(home, { recursive: true, mode: 0o700 });
    reap(home);
    const existing = fs.lstatSync(auth, { throwIfNoEntry: false });
    const config = setting(home, "config.toml");
    const store = tomlStatements(config?.toString() ?? "").tables[0].statements.find(
      ({ path }) => path.length === 1 && path[0] === "cli_auth_credentials_store")?.value;
    // Keyring entries are keyed by the real home. Dure never links auth.json
    // in an account overlay, but leave a user's own link to Codex as before.
    const direct = existing?.isSymbolicLink() || store === "keyring" || (store === "auto" && !existing);
    if (!direct) {
      const stage = join(home, `.dure-codex-login-${process.pid}-${randomBytes(12).toString("hex")}`);
      createPrivateFolder(stage);
      folder = stage;
      if (config) fs.writeFileSync(join(folder, "config.toml"), config, PRIVATE);
      const dotenv = setting(home, ".env");
      if (dotenv) fs.writeFileSync(join(folder, ".env"), dotenv, PRIVATE);
      if (store === "auto") args.unshift("-c", 'cli_auth_credentials_store="file"');
    }
    child = startCodex(args, { ...environment, CODEX_HOME: folder ?? home });
    const closed = once(child, "close");
    if (folder && child.pid) {
      try {
        fs.writeFileSync(join(folder, "child.pid"), String(child.pid), PRIVATE);
      } catch (error) {
        child.kill("SIGKILL");
        await closed;
        throw error;
      }
    }
    const [code] = await closed;
    if (canceled || code !== 0) return false;
    return direct || await publish(folder, auth, () => canceled, sleep);
  } catch {
    errorOutput(folder && child?.pid ? "Could not save the Codex login. The previous login is unchanged."
      : "Could not start Codex sign-in. Check that Codex is installed and the folder is accessible.");
    return false;
  } finally {
    clearTimeout(timer);
    stop();
    if (folder) {
      try {
        fs.rmSync(folder, REMOVE);
      } catch {
        errorOutput("Could not remove the temporary Codex folder. Dure will try again at the next sign-in.");
      }
    }
  }
}
