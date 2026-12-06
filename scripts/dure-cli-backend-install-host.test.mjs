import { spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  readlinkSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import {
  HOST_FACTS_SCRIPT,
  HOST_INSTALL_SCRIPT,
  HOST_READINESS_SCRIPT,
  HOST_ROLLBACK_SCRIPT,
  assessHost,
  hostReadiness,
  hostSteps,
  hostText,
  installedBuild,
  parseHostFacts,
  spaceRefusal,
  stepRollsBack,
} from "../cli/lib/backend-install-host.mjs";
import { LINUX_DEB_DURE_CLI_PAYLOAD } from "../cli/lib/release-assets.mjs";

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
  ...facts,
});

describe("what the host says about itself", () => {
  it("passes through any login shell as one single-quoted argument", () => {
    expect(HOST_INSTALL_SCRIPT).not.toMatch(/['\\\n]/);
  });

  it("is read without writing anything on the host", () => {
    const home = scratch("dure-backend-install-facts-");

    const result = spawnSync("/bin/sh", ["-s"], { input: HOST_FACTS_SCRIPT, env: { PATH: process.env.PATH, HOME: home } });
    const facts = parseHostFacts(result.stdout);

    expect(result.status).toBe(0);
    expect(Object.keys(facts)).toEqual(["system", "machine", "longBit", "libc", "freeKiB"]);
    expect(facts.freeKiB).toMatch(/^\d+$/);
    expect(readdirSync(home)).toEqual([]);
  });

  it("reads glibc from getconf or from ldd, and refuses below the control plane's minimum", () => {
    for (const libc of ["glibc 2.34", "ldd (Ubuntu GLIBC 2.39-0ubuntu8.9) 2.39", "ldd (GNU libc) 2.35"]) {
      expect(assessHost(linux({ libc }), { packageVersion: VERSION })).toEqual({
        arch: "x86_64",
        installedVersion: null,
        freeKiB: 50000000,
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

  it("asks for twice the package's installed size", () => {
    expect(spaceRefusal(2048, 1024)).toBeNull();
    expect(spaceRefusal(2047, 1024)).toMatchObject({ code: "backend_install_disk_insufficient" });
    expect(spaceRefusal(null, 1024).detail).toBe("the host did not report the free space in its home");
  });

  it("keeps lines but drops every other control character", () => {
    expect(hostText("a\u001b[31mb\u0085c‮d\ne", { lines: true })).toBe("a[31mbcd\ne");
    expect(hostText("a\nb\u0007")).toBe("a b");
  });
});

/**
 * A package's data archive: the CLI payload, whose Node stands in for
 * `dure install --global` by replacing the global commands the way promotion
 * does, and a launcher whose `backend activate` fails when the home says so.
 */
function packageData(root) {
  const tree = join(root, "tree");
  const payload = join(tree, LINUX_DEB_DURE_CLI_PAYLOAD);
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
    if [ -f "$HOME/activate-fails" ]; then echo "local_backend_root_unsafe"; exit 1; fi
    mkdir -p "$HOME/.dure/backend"
    echo '{"generation":"${GENERATION}","controlPlaneIdentity":{"executablePath":"'"$HOME"'/.local/share/hebbian-ide-cli/versions/new/bin/dure-control-plane"}}' > "$HOME/.dure/backend/control-plane.json"
    echo '{"status":"ready","authority":{"generation":"${GENERATION}"}}' ;;
  "backend prepare") echo '{"dependencies":[{"id":"claude-chat-runtime","label":"Claude chat runtime","ok":true}]}' ;;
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

function hostShell(home, script, input) {
  return spawnSync("/bin/sh", script === undefined ? ["-s"] : ["-c", script], {
    input,
    env: { PATH: process.env.PATH, HOME: home },
  });
}

describe("the host scripts under a real shell", () => {
  it("installs and activates the payload, then reports what is not ready yet", () => {
    const root = scratch("dure-backend-install-sh-");
    const home = join(root, "home");
    mkdirSync(home);

    const installed = hostShell(home, HOST_INSTALL_SCRIPT, packageData(root));
    const readiness = hostShell(home, undefined, HOST_READINESS_SCRIPT);

    expect(installed.status, installed.stderr.toString()).toBe(0);
    expect(installedBuild(hostSteps(installed.stdout).steps)).toEqual({
      buildId: "new",
      runningExecutable: `${home}/.local/share/hebbian-ide-cli/versions/new/bin/dure-control-plane`,
      current: true,
    });
    expect(readdirSync(join(home, ".cache"))).toEqual([]);
    expect(readiness.status).toBe(0);
    expect(hostReadiness(hostSteps(readiness.stdout).steps)).toEqual([
      { id: "dure-skills", label: "Dure skills", state: null, fixCommand: "dure skills install --global", guidance: null },
    ]);
  });

  it("puts back a source-built install's commands when activation fails", () => {
    const root = scratch("dure-backend-install-sh-");
    const home = join(root, "home");
    mkdirSync(home);
    const installRoot = homeWithOldInstall(home);
    writeFileSync(join(home, "activate-fails"), "");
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
    expect(readdirSync(join(home, ".cache"))).toEqual([]);
  });

  it("stops at a broken archive before backing anything up", () => {
    const root = scratch("dure-backend-install-sh-");
    const home = join(root, "home");
    mkdirSync(home);

    const installed = hostShell(home, HOST_INSTALL_SCRIPT, Buffer.from("not a gzip archive"));
    const { last } = hostSteps(installed.stdout);

    expect(installed.status).not.toBe(0);
    expect(last).toBe("extract");
    expect(stepRollsBack(last)).toBe(false);
    expect(readdirSync(join(home, ".cache"))).toEqual([]);
  });
});
