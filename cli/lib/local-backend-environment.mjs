import { existsSync, realpathSync, statSync } from "node:fs";
import { isAbsolute, join, relative } from "node:path";
import { spawnSync } from "./program-launch.mjs";
import { APP_IS_OPEN_ENVIRONMENT, APP_PROCESS_ENVIRONMENT } from "./local-backend-app-start.mjs";
import { CALLER_AGENT_ID_ENVIRONMENT } from "./contracts/caller-agent-environment.mjs";
import { POSIX_PROVIDER_INSTALLERS } from "./contracts/provider-installers.mjs";

function isInsideDirectory(candidate, directory) {
  const offset = relative(directory, candidate);
  return offset === "" || (!offset.startsWith("..") && !isAbsolute(offset));
}

function isExistingDirectory(path) {
  try {
    return statSync(path).isDirectory();
  } catch {
    return false;
  }
}

function resolvedOrSelf(path) {
  try {
    return realpathSync(path);
  } catch {
    return path;
  }
}

/** A safe working directory for a detached local backend when this process is
 * running inside a Linux AppImage mount (`APPDIR` with `AppRun`): uses the
 * folder the person launched from (`OWD`) when it still exists outside the
 * image, else `HOME`. Returns `undefined` when outside an AppImage so callers
 * keep their own working directory. */
export function localBackendServiceWorkingDirectory(
  environment = process.env,
  currentWorkingDirectory = process.cwd(),
  platform = process.platform,
) {
  if (platform === "win32") return undefined;
  const appDir = environment.APPDIR;
  if (!appDir || !isAbsolute(appDir) || !existsSync(join(appDir, "AppRun"))) {
    return undefined;
  }
  const imageFolders = [appDir];
  const resolvedAppDir = resolvedOrSelf(appDir);
  if (resolvedAppDir !== appDir) imageFolders.push(resolvedAppDir);
  const insideImage = (candidate) => {
    const resolved = resolvedOrSelf(candidate);
    return imageFolders.some(
      (folder) => isInsideDirectory(candidate, folder) || isInsideDirectory(resolved, folder),
    );
  };
  if (!insideImage(currentWorkingDirectory)) return undefined;
  for (const candidate of [environment.OWD, environment.HOME]) {
    if (
      candidate &&
      isAbsolute(candidate) &&
      isExistingDirectory(candidate) &&
      !insideImage(candidate)
    ) {
      return candidate;
    }
  }
  return undefined;
}

export const SERVICE_LAUNCH_SOCKET_ENVIRONMENT = "HMUX_SERVICE_LAUNCH_SOCKET";

/** Where the providers' own installers put their programs, below HOME. An
 * installer adds its folder to a shell profile, which a running backend read
 * before that, or never reads: a login shell skips `.zshrc` and `.bashrc`.
 * Without these folders "install it, then try again" fails until a restart. */
const INSTALLER_FOLDERS = Object.values(POSIX_PROVIDER_INSTALLERS).map(({ folder }) => folder);

/** Environment for a new local backend generation. Runtime identities travel
 * in validated arguments, never inherited Hmux selector variables, and the
 * calling Chat agent's identity stays with the caller: a backend started from
 * its tool shell would otherwise hand it to every process it launches. */
export function localBackendServiceEnvironment(environment, platform = process.platform) {
  const result = Object.fromEntries(
    Object.entries(environment).filter(
      ([name]) => ![
        "DURE_HMUX_BIN", "DURE_HMUX_RUNTIME_BIN", "HEBBIAN_HMUX_RUNTIME",
        "HMUX_DISCOVERY_ROOT", "HMUX_RUNTIME", SERVICE_LAUNCH_SOCKET_ENVIRONMENT,
        CALLER_AGENT_ID_ENVIRONMENT, APP_PROCESS_ENVIRONMENT, APP_IS_OPEN_ENVIRONMENT,
      ].includes(platform === "win32" ? name.toUpperCase() : name),
    ),
  );
  if (platform === "win32") return result;

  // Desktop provider preflight and managed pane launch use `SHELL -lc`.
  // The backend must not freeze a dev launcher's different provider PATH.
  // Import PATH only: shell startup cannot replace credential/app identities.
  const probe = spawnSync(environment.SHELL || "/bin/sh", ["-lc", "env -0"], {
    cwd: environment.HOME,
    env: environment,
    encoding: "utf8",
    timeout: 3_000,
    killSignal: "SIGKILL",
    maxBuffer: 256 * 1024,
    stdio: ["ignore", "pipe", "pipe"],
  });
  const path = probe.stdout?.split("\0").find((entry) => entry.startsWith("PATH="))?.slice(5);
  if (probe.error || probe.status !== 0 || !path) {
    const error = new Error("Could not resolve the login-shell provider PATH; review shell startup and retry.");
    error.code = "local_backend_login_environment_unavailable";
    throw error;
  }
  // Last, so a program the person's own PATH names stays the one that runs.
  const folders = environment.HOME ? INSTALLER_FOLDERS.map((folder) => join(environment.HOME, folder)) : [];
  return { ...result, PATH: [...new Set([...path.split(":"), ...folders])].join(":") };
}
