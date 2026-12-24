import { spawn, spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  readlinkSync,
  realpathSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { afterEach, describe, expect, it } from "vitest";
import {
  HOST_FACTS_SCRIPT,
  HOST_INSTALL_SCRIPT,
  HOST_LINGERING_SCRIPT,
  hostInstallCommand,
  hostLingering,
  hostReadinessScript,
  hostRollbackScript,
  assessHost,
  hostReadiness,
  hostReleaseCleanup,
  hostSteps,
  hostText,
  installedBuild,
  parseHostFacts,
  installSpace,
  olderBackendCommand,
  olderBackendState,
  stepRefusal,
  stepRollsBack,
} from "../cli/lib/backend-install-host.mjs";
import { BOOT_SERVICE_SCRIPT } from "../cli/lib/backend-boot-service.mjs";
import { stopsAtLogout } from "../cli/lib/host-lingering.mjs";
import { BACKEND_PAYLOAD_ROOT, LINUX_DEB_DURE_CLI_PAYLOAD } from "../cli/lib/release-assets.mjs";
import { writeGzipTar } from "./lib/gzip-tar.mjs";

const VERSION = "0.2.88";
const GENERATION = "local-v1-0123456789abcdef0123456789abcdef";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

function scratch(prefix) {
  const root = mkdtempSync(join(tmpdir(), prefix));
  roots.push(root);
  return root;
}

const linux = (facts = {}) => ({
  system: "Linux",
  machine: "x86_64",
  longBit: "64",
  libc: "glibc 2.39",
  freeKiB: "50000000",
  flock: "/usr/bin/flock",
  ...facts,
});

/** Whether this machine has `flock`, as every Linux host the install takes
 * does. Where it has none, the host scripts get a stand-in that takes no lock. */
const HAS_FLOCK = spawnSync("/bin/sh", ["-c", "command -v flock"]).status === 0;
const LOCK = "dure-backend-install.lock";
/** This run's token, and another computer's. */
const RUN = "0123456789abcdef0123456789abcdef";
const OTHER_RUN = "fedcba9876543210fedcba9876543210";
const HOST_ROLLBACK_SCRIPT = hostRollbackScript(RUN);
const HOST_READINESS_SCRIPT = hostReadinessScript(RUN);

describe("what the host says about itself", () => {
  it("passes through any login shell as one single-quoted argument", () => {
    expect(HOST_INSTALL_SCRIPT).not.toMatch(/['\\\n]/);
    expect(hostInstallCommand(RUN, { root: BACKEND_PAYLOAD_ROOT })).toBe(
      `/bin/sh -c '${HOST_INSTALL_SCRIPT}' dure-backend-install ${RUN} dure-cli`,
    );
    expect(hostInstallCommand(RUN, { root: `./${LINUX_DEB_DURE_CLI_PAYLOAD}`, allowDowngrade: true })).toBe(
      `/bin/sh -c '${HOST_INSTALL_SCRIPT}' dure-backend-install ${RUN} ./usr/lib/Dure/resources/dure-cli allow-downgrade`,
    );
    for (const made of [hostInstallCommand, hostRollbackScript, hostReadinessScript]) {
      expect(() => made("$(reboot)", { root: BACKEND_PAYLOAD_ROOT })).toThrow("backend_install_run_invalid");
    }
    for (const root of ["", "/", "../dure-cli", "a/../b", "/usr/lib", "dure cli", "$(reboot)", "a;b"]) {
      expect(() => hostInstallCommand(RUN, { root }), root).toThrow("backend_install_root_invalid");
    }
  });

  it("is read without writing anything on the host", () => {
    const home = scratch("dure-backend-install-facts-");

    const result = spawnSync("/bin/sh", ["-s"], { input: HOST_FACTS_SCRIPT, env: { PATH: process.env.PATH, HOME: home } });
    const facts = parseHostFacts(result.stdout);

    expect(result.status).toBe(0);
    expect(Object.keys(facts)).toEqual(["system", "machine", "longBit", "libc", "freeKiB", "flock"]);
    expect(facts.freeKiB).toMatch(/^\d+$/);
    expect(readdirSync(home)).toEqual([]);
  });

  it("reads glibc from getconf or from ldd, and refuses below the control plane's minimum", () => {
    for (const libc of ["glibc 2.34", "ldd (Ubuntu GLIBC 2.39-0ubuntu8.9) 2.39", "ldd (GNU libc) 2.35"]) {
      expect(assessHost(linux({ libc }), { packageVersion: VERSION })).toEqual({
        arch: "x86_64",
        installedVersion: null,
        runningVersion: null,
        freeKiB: 50000000,
        stopsAtLogout: false,
      });
    }
    expect(assessHost(linux({ libc: "glibc 2.33" }), { packageVersion: VERSION }).refusal).toEqual({
      code: "backend_install_libc_unsupported",
      detail: "that host has glibc 2.33; Dure needs 2.34 or later",
    });
    expect(assessHost(linux({ libc: "" }), { packageVersion: VERSION }).refusal.detail).toBe(
      "that host's C library is unknown",
    );
  });

  it("names a musl host as musl before anything about its word size", () => {
    expect(assessHost(linux({ libc: "musl libc (aarch64)", longBit: "" }), { packageVersion: VERSION }).refusal).toEqual({
      code: "backend_install_libc_unsupported",
      detail: "that host uses musl libc",
    });
  });

  it("reads an ARM64 host as the aarch64 package and ignores an unreadable installed release", () => {
    expect(
      assessHost(linux({ machine: "arm64", installed: "not json" }), { packageVersion: VERSION }),
    ).toMatchObject({ arch: "aarch64", installedVersion: null });
  });

  it("refuses a release older than the one running, and a host without flock", () => {
    const running = (version) =>
      `/home/dure/.local/share/hebbian-ide-cli/versions/${version}+0123456789abcdef/bin/dure-control-plane`;
    expect(assessHost(linux({ running: running("0.2.80") }), { packageVersion: VERSION })).toMatchObject({
      runningVersion: "0.2.80",
    });
    const installed = JSON.stringify({ packageVersion: "0.2.90" });
    expect(assessHost(linux({ installed }), { packageVersion: VERSION }).refusal.detail).toMatch(/^that host has Dure 0\.2\.90, newer/);
    // Only the record of what it ran is left there, as after its backend was removed.
    expect(assessHost(linux({ running: running("0.2.90") }), { packageVersion: VERSION }).refusal).toEqual({
      code: "backend_install_downgrade_refused",
      detail: `that host last ran Dure 0.2.90, newer than this computer's ${VERSION}; pass --allow-downgrade to install ${VERSION} there anyway`,
    });
    // A source build's path names no release.
    expect(assessHost(linux({ running: "/opt/dure/bin/dure-control-plane" }), { packageVersion: VERSION })).toMatchObject({
      runningVersion: null,
    });
    expect(assessHost(linux({ flock: "" }), { packageVersion: VERSION }).refusal.code).toBe(
      "backend_install_host_unsupported",
    );
  });

  it("says what an SSH login starts stops when it ends only where logind ends it and the user does not linger", () => {
    const login = (facts) => ({
      loginUser: "dure",
      KillUserProcesses: "yes",
      KillOnlyUsers: "",
      KillExcludeUsers: "",
      Linger: "no",
      ...facts,
    });

    expect(stopsAtLogout(login())).toBe(true);
    expect(stopsAtLogout(login({ Linger: "yes" }))).toBe(false);
    expect(stopsAtLogout(login({ KillUserProcesses: "no" }))).toBe(false);
    // A command outside a logind login states nothing, and nothing ends it.
    expect(stopsAtLogout({})).toBe(false);
    expect(stopsAtLogout(login({ loginUser: undefined }))).toBe(false);
    // logind's own rules: excluded users first (root while none is named),
    // then the users named for it, then KillUserProcesses.
    expect(stopsAtLogout(login({ KillExcludeUsers: "root dure" }))).toBe(false);
    expect(stopsAtLogout(login({ loginUser: "root" }))).toBe(false);
    expect(stopsAtLogout(login({ loginUser: "root", KillExcludeUsers: "nobody" }))).toBe(true);
    expect(stopsAtLogout(login({ KillOnlyUsers: "alice bob" }))).toBe(false);
    expect(stopsAtLogout(login({ KillUserProcesses: "no", KillOnlyUsers: "alice dure" }))).toBe(true);
    expect(assessHost(linux(login()), { packageVersion: VERSION }).stopsAtLogout).toBe(true);
  });

  it("asks for room for the payload twice, and a margin for the backend's own files", () => {
    const size = { payloadKiB: 260 * 1024 };
    expect(installSpace(584 * 1024, size)).toEqual({ neededKiB: 584 * 1024, refusal: null });
    expect(installSpace(584 * 1024 - 1, size)).toEqual({
      neededKiB: 584 * 1024,
      refusal: {
        code: "backend_install_disk_insufficient",
        detail: "the host's home has 584 MB free; installing needs 584 MB",
      },
    });
    expect(installSpace(null, size).refusal.detail).toBe("the host did not report the free space in its home");
  });

  it("asks an older release for twice its Debian package's installed size, as it always did", () => {
    expect(installSpace(2048, { packageKiB: 1024 })).toEqual({ neededKiB: 2048, refusal: null });
    expect(installSpace(2047, { packageKiB: 1024 })).toMatchObject({
      neededKiB: 2048,
      refusal: { code: "backend_install_disk_insufficient" },
    });
    for (const size of [{}, { payloadKiB: 1, packageKiB: 1 }]) {
      expect(() => installSpace(2048, size)).toThrow("backend_install_size_invalid");
    }
  });

  it("keeps lines but drops every other control character", () => {
    expect(hostText("a\u001b[31mb\u0085c‮d\ne", { lines: true })).toBe("a[31mbcd\ne");
    expect(hostText("a\nb\u0007")).toBe("a b");
  });
});

/**
 * A backend payload's tree: the CLI payload, whose Node stands in for
 * `dure install --global` by replacing the global commands the way promotion
 * does, and a launcher whose `backend activate` fails when the home says so.
 */
function payloadTree(root, entry = BACKEND_PAYLOAD_ROOT) {
  const tree = join(root, "tree");
  const payload = join(tree, entry);
  mkdirSync(join(payload, "versions", "new", "bin"), { recursive: true });
  writeFileSync(
    join(payload, "versions", "new", "bin", "node"),
    `#!/bin/sh
root="$HOME/.local/share/hebbian-ide-cli"
mkdir -p "$root/versions/new/bin" "$root/launcher" "$root/bin" "$HOME/.local/bin"
: > "$root/versions/new/bin/dure-control-plane"
ln -sfn versions/new "$root/current"
cat > "$root/launcher/dure.mjs" <<'EOF'
#!/bin/sh
case "$1 $2" in
  "backend activate")
    echo "\${DURE_TEST_LOGIN_VARIABLE:-unset}" > "$HOME/activate-login-variable"
    echo "$*" >> "$HOME/activate-arguments"
    echo x >> "$HOME/activate-tries"
    if [ -f "$HOME/activate-fails" ]; then cat "$HOME/activate-fails"; exit 1; fi
    if [ "$(wc -l < "$HOME/activate-tries")" -le "$(cat "$HOME/activate-recovering" 2>/dev/null || echo 0)" ]; then
      echo '{"error":{"code":"recovering"}}'; exit 2
    fi
    mkdir -p "$HOME/.dure/backend"
    echo '{"generation":"${GENERATION}","controlPlaneIdentity":{"executablePath":"'"$HOME"'/.local/share/hebbian-ide-cli/versions/new/bin/dure-control-plane"}}' > "$HOME/.dure/backend/control-plane.json"
    echo '{"status":"ready","authority":{"generation":"${GENERATION}"}}' ;;
  "backend releases")
    echo "$*" >> "$HOME/releases-arguments"
    [ -e "$HOME/.cache/dure-backend-install-rollback" ] && echo "undo backup still there"
    [ -e "$HOME/prepare-runtime-directory" ] && echo "after the chat runtime"
    echo '{"kind":"dure.releases.cleanup","integrations":[],"removed":[{"id":"old+1","version":"0.2.1","bytes":7}],"kept":[],"changed":[],"unrecognized":[],"unfinished":[],"unknown":null}' ;;
  "backend prepare")
    echo "$*" > "$HOME/prepare-arguments"
    echo "\${XDG_RUNTIME_DIR:-unset}" > "$HOME/prepare-runtime-directory"
    echo '{"dependencies":[{"id":"claude-chat-runtime","label":"Claude chat runtime","ok":true}]}' ;;
  "doctor --json") echo '{"dependencies":[{"id":"dure-skills","label":"Dure skills","ok":false,"fixCommand":"dure skills install --global"}]}'; exit 3 ;;
esac
EOF
chmod +x "$root/launcher/dure.mjs"
ln -sfn "$root/launcher/dure.mjs" "$root/bin/dure"
for command in dure hebbian-ade hebbian-ide; do ln -sfn "$root/launcher/dure.mjs" "$HOME/.local/bin/$command"; done
ln -sfn "$root/current/bin/dure-control-plane" "$HOME/.local/bin/dure-control-plane"
echo "{\\"schemaVersion\\":1,\\"buildId\\":\\"new\\",\\"installRoot\\":\\"$root\\"}"
`,
  );
  chmodSync(join(payload, "versions", "new", "bin", "node"), 0o755);
  symlinkSync("versions/new", join(payload, "current"));
  return tree;
}

/** The backend payload of `payloadTree`, as a gzip tar. */
function packageData(root) {
  const archive = join(root, "payload.tar.gz");
  expect(spawnSync("tar", ["-czf", archive, "-C", payloadTree(root), BACKEND_PAYLOAD_ROOT]).status).toBe(0);
  return readFileSync(archive);
}

/** The data member of a Debian package from before the backend payloads: the
 * same payload inside the desktop app's files, from `./`. */
function debData(root) {
  const tree = payloadTree(root, LINUX_DEB_DURE_CLI_PAYLOAD);
  writeFileSync(join(tree, "usr", "unrelated"), "the desktop app");
  const archive = join(root, "data.tar.gz");
  expect(spawnSync("tar", ["-czf", archive, "-C", tree, "."]).status).toBe(0);
  return readFileSync(archive);
}

/** A home with a source-built Dure already installed: version `old`. */
function homeWithOldInstall(home) {
  const root = join(home, ".local", "share", "hebbian-ide-cli");
  mkdirSync(join(root, "versions", "old", "bin"), { recursive: true });
  mkdirSync(join(root, "launcher"));
  mkdirSync(join(root, "bin"));
  mkdirSync(join(home, ".local", "bin"));
  writeFileSync(join(root, "versions", "old", "bin", "dure-control-plane"), "old control plane");
  symlinkSync("versions/old", join(root, "current"));
  writeFileSync(join(root, "launcher", "dure.mjs"), "#!/bin/sh\necho old launcher\n", { mode: 0o755 });
  symlinkSync(join(root, "launcher", "dure.mjs"), join(root, "bin", "dure"));
  symlinkSync(join(root, "launcher", "dure.mjs"), join(home, ".local", "bin", "dure"));
  symlinkSync(join(root, "current", "bin", "dure-control-plane"), join(home, ".local", "bin", "dure-control-plane"));
  return root;
}

/**
 * `systemctl` and `loginctl` for the host scripts, in place of this computer's
 * own. The home keeps the state: `lingering`, which `loginctl` creates only
 * when `allowLingering`, and `service-active`, which the service leaves when
 * its condition held and its command worked. `system: "offline"` is a host that
 * did not boot with systemd; `killUserProcesses` is logind's setting.
 */
function fakeSystemd(home, { system, allowLingering, killUserProcesses }) {
  const bin = join(home, "bin");
  mkdirSync(bin);
  const units = "$HOME/.config/systemd/user";
  writeFileSync(
    join(bin, "systemctl"),
    `#!/bin/sh
case "$*" in
  is-system-running) echo ${system}; [ ${system} = running ]; exit ;;
  "--user "*) [ -n "$XDG_RUNTIME_DIR" ] || { echo "Failed to connect to bus" >&2; exit 1; } ;;
esac
case "$*" in
  "--user daemon-reload" | "--user reset-failed dure-backend.service") ;;
  "--user restart dure-backend.service")
    rm -f "$HOME/service-active"
    [ -f "$HOME/lingering" ] || exit 0
    if [ -f "$HOME/service-fails" ]; then echo "Job for dure-backend.service failed." >&2; exit 1; fi
    : > "$HOME/service-active" ;;
  "--user show dure-backend.service --property=UnitFileState --property=ActiveState")
    if [ ! -f "${units}/dure-backend.service" ]; then echo UnitFileState=;
    elif [ -L "${units}/default.target.wants/dure-backend.service" ]; then echo UnitFileState=enabled; else echo UnitFileState=disabled; fi
    if [ -f "$HOME/service-active" ]; then echo ActiveState=active; else echo ActiveState=inactive; fi ;;
  *) echo "unexpected systemctl $*" >&2; exit 64 ;;
esac
`,
    { mode: 0o755 },
  );
  writeFileSync(
    join(bin, "loginctl"),
    `#!/bin/sh
case "$1" in
  enable-linger) ${allowLingering ? ': > "$HOME/lingering"' : 'echo "Could not enable linger: Access denied" >&2; exit 1'} ;;
  show-user) if [ -f "$HOME/lingering" ]; then echo Linger=yes; else echo Linger=no; fi ;;
  show-session) printf 'KillOnlyUsers=\nKillExcludeUsers=\nKillUserProcesses=%s\n' ${killUserProcesses} ;;
  *) echo "unexpected loginctl $*" >&2; exit 64 ;;
esac
`,
    { mode: 0o755 },
  );
}

/** An empty home on a host with systemd, as `fakeSystemd` takes it. */
function hostHome(root, { system = "running", allowLingering = true, killUserProcesses = "no" } = {}) {
  const home = join(root, "home");
  mkdirSync(home);
  fakeSystemd(home, { system, allowLingering, killUserProcesses });
  if (!HAS_FLOCK) writeFileSync(join(home, "bin", "flock"), "#!/bin/sh\nexit 0\n", { mode: 0o755 });
  // The rests between activation tries, recorded instead of spent.
  writeFileSync(join(home, "bin", "sleep"), '#!/bin/sh\necho "$*" >> "$HOME/rests"\n', { mode: 0o755 });
  return home;
}

/** `script` as the install's `/bin/sh -c`, with this run's token and what
 * else its command passes, or the input as a script on stdin. */
function hostShell(home, script, input, run = RUN, passed = [BACKEND_PAYLOAD_ROOT]) {
  return spawnSync("/bin/sh", script === undefined ? ["-s"] : ["-c", script, "dure-backend-install", run, ...passed], {
    input,
    env: hostEnvironment(home),
  });
}

function hostEnvironment(home) {
  return { PATH: `${join(home, "bin")}:${process.env.PATH}`, HOME: home, SHELL: "/bin/sh" };
}

describe("a host that ends a user's processes at logout", () => {
  /** What the facts say about the login of an SSH command that logind
   * registered as session 7. */
  function loginFacts(home) {
    const result = spawnSync("/bin/sh", ["-s"], {
      input: HOST_FACTS_SCRIPT,
      env: { ...hostEnvironment(home), XDG_SESSION_ID: "7" },
    });
    expect(result.status).toBe(0);
    return parseHostFacts(result.stdout);
  }

  it("is read from logind within a login, without writing anything", () => {
    const home = hostHome(scratch("dure-backend-install-logout-"), { killUserProcesses: "yes" });

    const facts = loginFacts(home);

    expect(facts).toMatchObject({
      loginUser: spawnSync("id", ["-un"]).stdout.toString().trim(),
      KillUserProcesses: "yes",
      KillOnlyUsers: "",
      KillExcludeUsers: "",
      Linger: "no",
    });
    expect(stopsAtLogout(facts)).toBe(facts.loginUser !== "root");
    expect(readdirSync(home)).toEqual(["bin"]);
  });

  it("still reads the host when loginctl can't say whether the user lingers", () => {
    const home = hostHome(scratch("dure-backend-install-logout-"), { killUserProcesses: "yes" });
    writeFileSync(
      join(home, "bin", "loginctl"),
      `#!/bin/sh
case "$1" in
  show-session) printf 'KillOnlyUsers=\\nKillExcludeUsers=\\nKillUserProcesses=yes\\n' ;;
  *) echo "Failed to get user: Connection timed out" >&2; exit 1 ;;
esac
`,
      { mode: 0o755 },
    );

    const facts = loginFacts(home);

    expect(facts.Linger).toBeUndefined();
    expect(facts.KillUserProcesses).toBe("yes");
  });

  it("lets the user linger when it allows that, and says what it answered when it does not", () => {
    const allowing = hostHome(scratch("dure-backend-install-logout-"), { killUserProcesses: "yes" });
    const refusing = hostHome(scratch("dure-backend-install-logout-"), {
      killUserProcesses: "yes",
      allowLingering: false,
    });

    const allowed = hostShell(allowing, undefined, HOST_LINGERING_SCRIPT);
    const refused = hostShell(refusing, undefined, HOST_LINGERING_SCRIPT);

    expect(allowed.status).toBe(0);
    expect(hostLingering(allowed.stdout)).toEqual({ lingers: true, said: null });
    expect(existsSync(join(allowing, "lingering"))).toBe(true);
    expect(stopsAtLogout(loginFacts(allowing))).toBe(false);
    expect(refused.status).toBe(0);
    expect(hostLingering(refused.stdout)).toEqual({
      lingers: false,
      said: "Could not enable linger: Access denied",
    });
  });
});

describe("the record that Dure turned lingering on", () => {
  const recordOf = (home) => join(home, ".dure", "backend", "lingering-turned-on");
  const pendingOf = (home) => join(home, ".cache", "dure-backend-install-lingering");
  const TIME = /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ\n$/;
  const EARLIER = "2026-01-01T00:00:00Z\n";
  /** What the host printed for the install's step, and for the boot service's
   * once the backend it started has its folder. */
  const ask = (home) => hostShell(home, undefined, HOST_LINGERING_SCRIPT).stdout.toString();
  const boot = (home) => {
    mkdirSync(dirname(recordOf(home)), { recursive: true });
    return hostShell(home, undefined, BOOT_SERVICE_SCRIPT).stdout.toString();
  };
  const newHome = (options) =>
    hostHome(scratch("dure-backend-install-linger-"), { killUserProcesses: "yes", ...options });

  it("waits outside Dure's folder, which only the backend makes, then is kept there with when", () => {
    const home = newHome();

    expect(ask(home)).toBe("Linger=yes\n");

    const asked = readFileSync(pendingOf(home), "utf8");
    expect(asked).toMatch(TIME);
    expect(statSync(pendingOf(home)).mode & 0o777).toBe(0o600);
    expect(existsSync(join(home, ".dure"))).toBe(false);
    expect(boot(home)).toContain("Linger=yes\n");
    expect(readFileSync(recordOf(home), "utf8")).toBe(asked);
    expect(existsSync(pendingOf(home))).toBe(false);
    // Another install finds a user who lingers, and leaves the record.
    writeFileSync(recordOf(home), EARLIER);
    ask(home);
    boot(home);
    expect(readFileSync(recordOf(home), "utf8")).toBe(EARLIER);
  });

  it("is kept where only the boot service asks", () => {
    const home = newHome({ killUserProcesses: "no" });
    boot(home);
    expect(readFileSync(recordOf(home), "utf8")).toMatch(TIME);
  });

  it("is not kept for a user who lingered before, or whose state logind didn't give", () => {
    const lingered = newHome();
    writeFileSync(join(lingered, "lingering"), "");
    const unknown = newHome();
    const loginctl = join(unknown, "bin", "loginctl");
    const answers = readFileSync(loginctl, "utf8");
    const silent = answers.replace("echo Linger=no;", 'echo "not logged in or lingering" >&2; exit 1;');
    expect(silent).not.toBe(answers);
    writeFileSync(loginctl, silent, { mode: 0o755 });

    for (const home of [lingered, unknown]) {
      expect(ask(home)).toBe("Linger=yes\n");
      boot(home);
      expect([existsSync(pendingOf(home)), existsSync(recordOf(home))]).toEqual([false, false]);
    }
  });

  it("goes when the user no longer lingers and the host refuses it now", () => {
    const home = newHome({ allowLingering: false });
    for (const path of [recordOf(home), pendingOf(home)]) {
      mkdirSync(dirname(path), { recursive: true });
      writeFileSync(path, EARLIER);
    }

    expect(ask(home)).toBe("Could not enable linger: Access denied\nLinger=no\n");
    expect([existsSync(pendingOf(home)), existsSync(recordOf(home))]).toEqual([false, false]);
  });

  it("is not kept when another turned lingering on while Dure was refused", () => {
    const home = newHome({ allowLingering: false });
    const loginctl = join(home, "bin", "loginctl");
    writeFileSync(
      loginctl,
      readFileSync(loginctl, "utf8").replace("exit 1 ;;", ': > "$HOME/lingering"; exit 1 ;;'),
      { mode: 0o755 },
    );

    expect(ask(home)).toBe("Could not enable linger: Access denied\nLinger=yes\n");
    expect(existsSync(pendingOf(home))).toBe(false);
  });

  it("is left out without a word where it can't be written", () => {
    const home = newHome();
    writeFileSync(join(home, ".cache"), "in the way");
    expect(ask(home)).toBe("Linger=yes\n");
  });
});

describe("the host scripts under a real shell", () => {
  it("installs and activates the payload as the release writes it, then reports what is not ready yet", async () => {
    const root = scratch("dure-backend-install-sh-");
    const home = hostHome(root);
    const released = join(root, "released.tar.gz");
    await writeGzipTar({ directory: payloadTree(root), name: BACKEND_PAYLOAD_ROOT, output: released, mode: (stat) => stat.mode & 0o777 });

    const installed = hostShell(home, HOST_INSTALL_SCRIPT, readFileSync(released));
    const readiness = hostShell(home, undefined, HOST_READINESS_SCRIPT);

    expect(installed.status, installed.stderr.toString()).toBe(0);
    expect(installedBuild(hostSteps(installed.stdout).steps)).toEqual({
      buildId: "new",
      runningExecutable: `${home}/.local/share/hebbian-ide-cli/versions/new/bin/dure-control-plane`,
      current: true,
    });
    expect(readdirSync(join(home, ".cache"))).toEqual([LOCK]);
    expect(readiness.status).toBe(0);
    expect(hostReadiness(hostSteps(readiness.stdout).steps)).toEqual([
      { id: "dure-skills", label: "Dure skills", state: null, fixCommand: "dure skills install --global", guidance: null },
    ]);
  });

  it("removes unused releases once the undo backup is gone, before the chat runtime takes its room", () => {
    const root = scratch("dure-backend-install-sh-");
    const home = hostHome(root);
    expect(hostShell(home, HOST_INSTALL_SCRIPT, packageData(root)).status).toBe(0);
    expect(existsSync(join(home, ".cache", "dure-backend-install-rollback"))).toBe(true);

    const { steps } = hostSteps(hostShell(home, undefined, HOST_READINESS_SCRIPT).stdout);

    expect(readFileSync(join(home, "releases-arguments"), "utf8")).toBe("backend releases prune --yes --json\n");
    expect(steps.get("releases")).toHaveLength(1);
    // An install never fetches it for a host that has none yet.
    expect(readFileSync(join(home, "prepare-arguments"), "utf8")).toBe("backend prepare --if-present --json\n");
    expect(hostReleaseCleanup(steps)).toMatchObject({ removed: [{ version: "0.2.1", bytes: 7 }], unknown: null });
  });

  it("lets the activation replace a newer release only in a run allowed to downgrade", () => {
    const activation = (passed) => {
      const home = hostHome(scratch("dure-backend-install-sh-"));
      const installed = hostShell(home, HOST_INSTALL_SCRIPT, packageData(join(home, "..")), RUN, passed);
      expect(installed.status, installed.stderr.toString()).toBe(0);
      return readFileSync(join(home, "activate-arguments"), "utf8");
    };

    expect(activation([BACKEND_PAYLOAD_ROOT])).toBe("backend activate --json\n");
    expect(activation([BACKEND_PAYLOAD_ROOT, "allow-downgrade"])).toBe("backend activate --json --allow-downgrade\n");
  });

  it("installs the payload from an older release's Debian package data", () => {
    const root = scratch("dure-backend-install-sh-");
    const home = hostHome(root);

    const installed = hostShell(home, HOST_INSTALL_SCRIPT, debData(root), RUN, [`./${LINUX_DEB_DURE_CLI_PAYLOAD}`]);

    expect(installed.status, installed.stderr.toString()).toBe(0);
    expect(installedBuild(hostSteps(installed.stdout).steps)).toMatchObject({ buildId: "new", current: true });
    // The staging folder went; the backup stays for the readiness step.
    expect(readdirSync(join(home, ".cache")).sort()).toEqual(["dure-backend-install-rollback", LOCK]);
  });

  it("puts back a source-built install's commands when activation fails", () => {
    const root = scratch("dure-backend-install-sh-");
    const home = hostHome(root);
    const installRoot = homeWithOldInstall(home);
    writeFileSync(join(home, "activate-fails"), "local_backend_root_unsafe");
    const before = {
      current: readlinkSync(join(installRoot, "current")),
      dure: readlinkSync(join(home, ".local", "bin", "dure")),
      controlPlane: readlinkSync(join(home, ".local", "bin", "dure-control-plane")),
    };

    const installed = hostShell(home, HOST_INSTALL_SCRIPT, packageData(root));
    const { last } = hostSteps(installed.stdout);
    expect(installed.status).not.toBe(0);
    expect(last).toBe("activate");
    expect(stepRollsBack(last)).toBe(true);
    expect(readlinkSync(join(installRoot, "current"))).toBe("versions/new");

    const rolledBack = hostShell(home, undefined, HOST_ROLLBACK_SCRIPT);

    expect(rolledBack.stdout.toString()).toBe("restored\n");
    expect({
      current: readlinkSync(join(installRoot, "current")),
      dure: readlinkSync(join(home, ".local", "bin", "dure")),
      controlPlane: readlinkSync(join(home, ".local", "bin", "dure-control-plane")),
    }).toEqual(before);
    expect(readFileSync(join(installRoot, "launcher", "dure.mjs"), "utf8")).toBe("#!/bin/sh\necho old launcher\n");
    expect(existsSync(join(home, ".local", "bin", "hebbian-ade"))).toBe(false);
    expect(readdirSync(join(home, ".cache"))).toEqual([LOCK]);
  });

  it("keeps the new commands once the backend there is the new one", () => {
    const root = scratch("dure-backend-install-sh-");
    const home = hostHome(root);
    const installRoot = homeWithOldInstall(home);
    writeFileSync(join(home, "activate-fails"), '{"error":{"code":"recovering"}}');
    expect(hostShell(home, HOST_INSTALL_SCRIPT, packageData(root)).status).not.toBe(0);
    mkdirSync(join(home, ".dure", "backend"), { recursive: true });
    const switched = (build) => writeFileSync(join(home, ".dure", "backend", "control-plane.json"), JSON.stringify({
      controlPlaneIdentity: { executablePath: join(realpathSync(installRoot), "versions", build, "bin", "dure-control-plane") },
    }));

    switched("new");
    expect(hostShell(home, undefined, HOST_ROLLBACK_SCRIPT).stdout.toString()).toBe("kept\n");
    expect(readlinkSync(join(installRoot, "current"))).toBe("versions/new");
    expect(readdirSync(join(home, ".cache"))).toEqual([LOCK]);

    // The old backend is still the one there.
    const again = join(root, "again");
    mkdirSync(again);
    expect(hostShell(home, HOST_INSTALL_SCRIPT, packageData(again)).status).not.toBe(0);
    switched("old");
    expect(hostShell(home, undefined, HOST_ROLLBACK_SCRIPT).stdout.toString()).toBe("restored\n");
  });

  it("names the installed build's own command after its activation waited for an older backend", () => {
    const root = scratch("dure-backend-install-sh-");
    // A quote and a space, as a home can have: the command has to survive a paste.
    const place = join(root, "it's a host");
    mkdirSync(place);
    const home = hostHome(place);
    homeWithOldInstall(home);
    const failedWith = (answer) => {
      writeFileSync(join(home, "activate-fails"), answer);
      const payload = join(root, String(answer.length));
      mkdirSync(payload);
      const { steps } = hostSteps(hostShell(home, HOST_INSTALL_SCRIPT, packageData(payload)).stdout);
      expect(hostShell(home, undefined, HOST_ROLLBACK_SCRIPT).stdout.toString()).toBe("restored\n");
      return olderBackendCommand(steps);
    };

    const command = failedWith('{"error":{"code":"local_backend_login_environment_unavailable"}}');
    expect(command).toBeNull();
    const held = failedWith('{"error":{"code":"recovering"}}');
    const dure = join(home, ".local/share/hebbian-ide-cli/versions/new/bin/dure");
    writeFileSync(dure, '#!/bin/sh\necho "ran: $*"\n', { mode: 0o755 });
    expect(spawnSync("/bin/sh", ["-c", `${held} --json`], { encoding: "utf8" }).stdout).toBe("ran: backend previous --json\n");
  });

  it("takes an older backend for the cause only while nothing can stop it the usual way", () => {
    const states = ["hung", "unreachable", "unverified", "answers", "none"];
    expect(states.map((state) => olderBackendState(Buffer.from(JSON.stringify({ state }))))).toEqual(
      ["hung", "unreachable", "unverified", null, null]);
    expect(olderBackendState(Buffer.from("Unknown command: dure backend previous"))).toBeNull();
  });

  it("leaves what another install backed up since alone, in its rollback and its check", () => {
    const root = scratch("dure-backend-install-sh-");
    const home = hostHome(root);
    const installRoot = homeWithOldInstall(home);
    writeFileSync(join(home, "activate-fails"), "local_backend_root_unsafe");
    expect(hostShell(home, HOST_INSTALL_SCRIPT, packageData(root), OTHER_RUN).status).not.toBe(0);

    const rolledBack = hostShell(home, undefined, HOST_ROLLBACK_SCRIPT);
    hostShell(home, undefined, HOST_READINESS_SCRIPT);

    expect(rolledBack.stdout.toString()).toBe("superseded\n");
    expect(readlinkSync(join(installRoot, "current"))).toBe("versions/new");
    expect(readFileSync(join(home, ".cache", "dure-backend-install-rollback", "run"), "utf8")).toBe(`${OTHER_RUN}\n`);
  });

  it("asks activate again while the backend still answers recovering, and keeps its last answer", () => {
    const root = scratch("dure-backend-install-sh-");
    const home = hostHome(root);
    writeFileSync(join(home, "activate-recovering"), "2");

    const installed = hostShell(home, HOST_INSTALL_SCRIPT, packageData(root));

    expect(installed.status, installed.stderr.toString()).toBe(0);
    expect(readFileSync(join(home, "activate-tries"), "utf8").split("\n").filter(Boolean)).toHaveLength(3);
    expect(readFileSync(join(home, "rests"), "utf8")).toBe("3\n".repeat(2));
    expect(installedBuild(hostSteps(installed.stdout).steps)).toMatchObject({ current: true });
  });

  it("gives up after its last try, and the failure rolls back", () => {
    const root = scratch("dure-backend-install-sh-");
    const home = hostHome(root);
    writeFileSync(join(home, "activate-recovering"), "99");

    const installed = hostShell(home, HOST_INSTALL_SCRIPT, packageData(root));
    const { steps, last } = hostSteps(installed.stdout);

    expect(installed.status).not.toBe(0);
    expect(last).toBe("activate");
    expect(stepRollsBack(last)).toBe(true);
    expect(steps.get("activate").join("\n").trim()).toBe('{"error":{"code":"recovering"}}');
    expect(readFileSync(join(home, "activate-tries"), "utf8").split("\n").filter(Boolean)).toHaveLength(10);
    expect(readFileSync(join(home, "rests"), "utf8")).toBe("3\n".repeat(9));
  });

  it.skipIf(!HAS_FLOCK)("refuses at once while another computer installs there", async () => {
    const root = scratch("dure-backend-install-sh-");
    const home = hostHome(root);
    mkdirSync(join(home, ".cache"));
    const lock = join(home, ".cache", LOCK);
    const holder = spawn("flock", [lock, "sleep", "30"], { stdio: "ignore" });
    try {
      while (spawnSync("flock", ["-n", lock, "true"]).status === 0) await delay(20);

      const installed = hostShell(home, HOST_INSTALL_SCRIPT, packageData(root));
      const { last } = hostSteps(installed.stdout);

      expect(installed.status).toBe(75);
      expect(last).toBe("lock");
      expect(stepRefusal(last, installed.status)).toBe("backend_install_host_busy");
      expect(stepRollsBack(last)).toBe(false);
      expect(existsSync(join(home, ".local"))).toBe(false);
    } finally {
      holder.kill();
    }
  });

  it("reads a lock it could not take for another reason as a failure, not a busy host", () => {
    const root = scratch("dure-backend-install-sh-");
    const home = hostHome(root);
    // A directory where the lock file goes: the lock step can't open it.
    mkdirSync(join(home, ".cache", LOCK), { recursive: true });

    const installed = hostShell(home, HOST_INSTALL_SCRIPT, packageData(root));
    const { last } = hostSteps(installed.stdout);

    expect(installed.status).not.toBe(0);
    expect(last).toBe("lock");
    expect(stepRefusal(last, installed.status)).toBeUndefined();
    expect(stepRefusal("lock", 1)).toBeUndefined();
    expect(stepRefusal("extract", 75)).toBeUndefined();
    expect(existsSync(join(home, ".local"))).toBe(false);
  });

  it("stops at a broken archive before backing anything up", () => {
    const root = scratch("dure-backend-install-sh-");
    const home = hostHome(root);

    const installed = hostShell(home, HOST_INSTALL_SCRIPT, Buffer.from("not a gzip archive"));
    const { last } = hostSteps(installed.stdout);

    expect(installed.status).not.toBe(0);
    expect(last).toBe("extract");
    expect(stepRollsBack(last)).toBe(false);
    expect(readdirSync(join(home, ".cache"))).toEqual([LOCK]);
  });
});

describe("starting the backend when the host boots", () => {
  const units = (home) => join(home, ".config", "systemd", "user");
  const unitFile = (home) => join(units(home), "dure-backend.service");
  const enabledLink = (home) => join(units(home), "default.target.wants", "dure-backend.service");

  function installedHome(systemd) {
    const root = scratch("dure-backend-install-boot-");
    const home = hostHome(root, systemd);
    const installed = hostShell(home, HOST_INSTALL_SCRIPT, packageData(root));
    expect(installed.status, installed.stderr.toString()).toBe(0);
    return home;
  }

  /** What the readiness script says about the start at boot; undefined when nothing is missing. */
  function missingBootStart(home) {
    const readiness = hostShell(home, undefined, HOST_READINESS_SCRIPT);
    expect(readiness.status).toBe(0);
    const missing = hostReadiness(hostSteps(readiness.stdout).steps);
    // The rest of the script still ran.
    expect(missing.map((item) => item.id)).toContain("dure-skills");
    return missing.find((item) => item.id === "start-at-boot");
  }

  it("enables a user service that systemd starts without a login", () => {
    const home = installedHome();
    expect(existsSync(unitFile(home))).toBe(false);

    expect(missingBootStart(home)).toBeUndefined();

    expect(readlinkSync(enabledLink(home))).toBe("../dure-backend.service");
    expect(existsSync(join(home, "service-active"))).toBe(true);
    // Without lingering, systemd ends every user service at the last logout.
    const unit = readFileSync(unitFile(home), "utf8");
    expect(unit).toMatch(/^ConditionPathExists=\/var\/lib\/systemd\/linger\/%u$/m);
    // Agents run in the control group of the service that started their backend.
    expect(unit).toMatch(/^KillMode=process$/m);
    expect(unit).toMatch(/^ExecStart=%s -lc "exec ~\/\.local\/bin\/dure backend activate"$/m);
  });

  it("names the command that allows it when the host refuses lingering", () => {
    const home = installedHome({ allowLingering: false });

    expect(missingBootStart(home)).toEqual({
      id: "start-at-boot",
      label: "start when the host boots",
      state: "lingering_off",
      fixCommand: "sudo loginctl enable-linger $USER",
      guidance: expect.stringMatching(
        /Run sudo loginctl enable-linger \$USER there once.*\(Could not enable linger: Access denied\)$/,
      ),
    });
    expect(readlinkSync(enabledLink(home))).toBe("../dure-backend.service");
  });

  it("writes no service on a host that did not boot with systemd", () => {
    const home = installedHome({ system: "offline" });

    expect(missingBootStart(home)).toMatchObject({ state: "no_systemd", fixCommand: "dure backend activate" });
    expect(existsSync(join(home, ".config"))).toBe(false);
  });

  it("activates in the login shell, as the service does at boot", () => {
    const root = scratch("dure-backend-install-boot-");
    const home = hostHome(root);
    writeFileSync(join(home, ".profile"), "export DURE_TEST_LOGIN_VARIABLE=from-profile\n");

    expect(hostShell(home, HOST_INSTALL_SCRIPT, packageData(root)).status).toBe(0);

    expect(readFileSync(join(home, "activate-login-variable"), "utf8")).toBe("from-profile\n");
  });

  it("says so when the service could not be written, before anything about lingering", () => {
    const home = installedHome({ allowLingering: false });
    writeFileSync(join(home, ".config"), "in the way of the units directory");

    const missing = missingBootStart(home);

    expect(missing).toMatchObject({ state: "not_written", fixCommand: null });
    expect(missing.guidance).toMatch(/^Its dure-backend service could not be written/);
  });

  it("leaves a service its user disabled disabled, without asking for lingering, and says so", () => {
    const home = installedHome();
    missingBootStart(home);
    rmSync(enabledLink(home));
    rmSync(join(home, "lingering"));
    writeFileSync(unitFile(home), "the unit of an earlier release");

    expect(missingBootStart(home)).toMatchObject({
      state: "disabled",
      fixCommand: "systemctl --user enable dure-backend",
    });
    expect(existsSync(join(home, "lingering"))).toBe(false);
    expect(readFileSync(unitFile(home), "utf8")).toContain("ExecStart=");
  });

  it("says so when a service that worked before no longer starts, with systemd's own words", () => {
    const home = installedHome();
    expect(missingBootStart(home)).toBeUndefined();
    writeFileSync(join(home, "service-fails"), "");

    expect(missingBootStart(home)).toMatchObject({
      state: "not_started",
      guidance: expect.stringContaining("(Job for dure-backend.service failed.)"),
    });
  });

  it("gives its runtime directory to systemd's commands only", () => {
    const home = installedHome();

    missingBootStart(home);

    expect(readFileSync(join(home, "prepare-runtime-directory"), "utf8")).toBe("unset\n");
  });

  it("changes nothing about the start at boot when the install fails", () => {
    const root = scratch("dure-backend-install-boot-");
    const home = hostHome(root);
    writeFileSync(join(home, "activate-fails"), "local_backend_root_unsafe");

    expect(hostShell(home, HOST_INSTALL_SCRIPT, packageData(root)).status).not.toBe(0);
    hostShell(home, undefined, HOST_ROLLBACK_SCRIPT);

    expect(existsSync(join(home, ".config"))).toBe(false);
    expect(existsSync(join(home, "lingering"))).toBe(false);
  });
});
