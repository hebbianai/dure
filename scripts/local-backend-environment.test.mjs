import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import {
  localBackendServiceEnvironment,
  localBackendServiceWorkingDirectory,
} from "../cli/lib/local-backend-environment.mjs";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

function fixture() {
  const root = mkdtempSync(join(tmpdir(), "backend-provider-path-"));
  roots.push(root);
  for (const name of ["npm", "standalone", "home"]) mkdirSync(join(root, name));
  for (const name of ["npm", "standalone"]) {
    writeFileSync(join(root, name, "codex"), `#!/bin/sh\nprintf '${name}\\n'\n`, { mode: 0o700 });
  }
  const shell = join(root, "login-shell");
  writeFileSync(shell, '#!/bin/sh\n[ "$1" = -lc ] || exit 9\nexport PATH="$LOGIN_PROVIDER_PATH"\nexport CODEX_HOME=/untrusted-shell-home\nexec /bin/sh -c "$2"\n', { mode: 0o700 });
  return {
    root,
    environment: {
      HOME: join(root, "home"), CODEX_HOME: join(root, "codex"),
      CODEX_SQLITE_HOME: join(root, "canonical"), DURE_HOME: join(root, "dure"),
      HMUX_DISCOVERY_ROOT: join(root, "discovery"), DURE_HMUX_BIN: "/exact/hmux",
      HMUX_SERVICE_LAUNCH_SOCKET: join(root, "host-svc.sock"),
      DURE_APP_CHANNEL: "qa-path", DURE_AGENT_ID: "agent-caller", SHELL: shell,
      PATH: `${join(root, "npm")}:/usr/bin:/bin`,
      LOGIN_PROVIDER_PATH: `${join(root, "standalone")}:/usr/bin:/bin`,
    },
  };
}

describe.skipIf(process.platform === "win32")("local backend provider environment", () => {
  it("launches the login-shell provider instead of an inherited second installation", () => {
    const { environment } = fixture();
    const inherited = spawnSync("/usr/bin/env", ["codex"], { env: environment, encoding: "utf8" });
    expect(inherited.stdout.trim()).toBe("npm");
    const launchEnvironment = localBackendServiceEnvironment(environment);
    const launched = spawnSync("/usr/bin/env", ["codex"], { env: launchEnvironment, encoding: "utf8" });
    expect(launched.status).toBe(0);
    expect(launched.stdout.trim()).toBe("standalone");
    expect(launchEnvironment.CODEX_HOME).toBe(environment.CODEX_HOME);
    expect(launchEnvironment.CODEX_SQLITE_HOME).toBe(environment.CODEX_SQLITE_HOME);
    expect(launchEnvironment.DURE_APP_CHANNEL).toBe("qa-path");
    expect(launchEnvironment.HMUX_DISCOVERY_ROOT).toBeUndefined();
    expect(launchEnvironment.DURE_HMUX_BIN).toBeUndefined();
    expect(launchEnvironment.HMUX_SERVICE_LAUNCH_SOCKET).toBeUndefined();
    // A backend started from a Chat agent's tool shell must not pass that
    // agent's identity to every process it launches.
    expect(launchEnvironment.DURE_AGENT_ID).toBeUndefined();
    expect(environment.PATH).toContain("/npm:");
  });

  it("finds a provider that is installed while the backend runs, after the person's own PATH", () => {
    const { root, environment } = fixture();
    const { PATH } = localBackendServiceEnvironment(environment);
    const run = (program) =>
      spawnSync("/usr/bin/env", [program], { env: { ...environment, PATH }, encoding: "utf8" });
    const install = (folder, program) => {
      mkdirSync(join(root, "home", folder), { recursive: true });
      writeFileSync(join(root, "home", folder, program), "#!/bin/sh\nprintf 'installed\\n'\n", { mode: 0o700 });
    };
    expect(run("kimi").status).toBe(127);
    install(".kimi-code/bin", "kimi");
    expect(run("kimi").stdout.trim()).toBe("installed");
    install(".local/bin", "codex");
    expect(run("codex").stdout.trim()).toBe("standalone");
    expect(localBackendServiceEnvironment({ ...environment, LOGIN_PROVIDER_PATH: PATH }).PATH).toBe(PATH);
  });

  it("refuses a failed login-shell probe without choosing the inherited provider", () => {
    const { environment } = fixture();
    writeFileSync(environment.SHELL, "#!/bin/sh\nexit 7\n");
    expect(() => localBackendServiceEnvironment(environment)).toThrowError(
      expect.objectContaining({ code: "local_backend_login_environment_unavailable" }),
    );
  });

  it("refuses a successful probe that did not return a provider PATH", () => {
    const { environment } = fixture();
    writeFileSync(environment.SHELL, "#!/bin/sh\nprintf 'HOME=/other\\0'\n");
    expect(() => localBackendServiceEnvironment(environment)).toThrowError(
      expect.objectContaining({ code: "local_backend_login_environment_unavailable" }),
    );
  });

  it("keeps Windows on its inherited executable environment", () => {
    const { environment } = fixture();
    writeFileSync(environment.SHELL, "#!/bin/sh\nexit 7\n");
    expect(localBackendServiceEnvironment(environment, "win32").PATH).toBe(environment.PATH);
  });

  it("moves a detached backend out of an AppImage mount to OWD, then HOME", () => {
    const root = mkdtempSync(join(tmpdir(), "backend-appimage-cwd-"));
    roots.push(root);
    const image = join(root, "image");
    const imageUsr = join(image, "usr");
    const owd = join(root, "launch-dir");
    const home = join(root, "home");
    const outside = join(root, "outside");
    for (const dir of [imageUsr, owd, home, outside]) mkdirSync(dir, { recursive: true });
    writeFileSync(join(image, "AppRun"), "");
    const linkToImage = join(root, "link-to-image");
    symlinkSync(imageUsr, linkToImage);

    expect(
      localBackendServiceWorkingDirectory({ APPDIR: image, OWD: owd, HOME: home }, imageUsr),
    ).toBe(owd);
    expect(
      localBackendServiceWorkingDirectory(
        { APPDIR: image, OWD: join(root, "gone"), HOME: home },
        imageUsr,
      ),
    ).toBe(home);
    expect(
      localBackendServiceWorkingDirectory({ APPDIR: image, OWD: linkToImage, HOME: home }, imageUsr),
    ).toBe(home);
    expect(
      localBackendServiceWorkingDirectory({ APPDIR: image, OWD: owd, HOME: home }, outside),
    ).toBeUndefined();
    expect(
      localBackendServiceWorkingDirectory({ OWD: owd, HOME: home }, imageUsr),
    ).toBeUndefined();
  });
});
