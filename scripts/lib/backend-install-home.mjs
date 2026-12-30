import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, readFileSync, symlinkSync, writeFileSync } from "node:fs";
import { createServer } from "node:https";
import { join } from "node:path";
import { BACKEND_PAYLOAD_ROOT } from "../../cli/lib/release-assets.mjs";

// A disposable home on a Linux host, and a backend payload small enough to
// install there, for the tests that run what `dure backend install` sends to
// a host under a real shell.

const GENERATION = "local-v1-0123456789abcdef0123456789abcdef";

/** Whether this machine has `flock`, as every Linux host the install takes
 * does. Where it has none, the host scripts get a stand-in that takes no lock. */
export const HAS_FLOCK = spawnSync("/bin/sh", ["-c", "command -v flock"]).status === 0;

/**
 * A backend payload's tree: the CLI payload, whose Node stands in for
 * `dure install --global` by replacing the global commands the way promotion
 * does, and a launcher whose `backend activate` fails when the home says so.
 */
export function payloadTree(root, entry = BACKEND_PAYLOAD_ROOT) {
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
export function packageData(root) {
  const archive = join(root, "payload.tar.gz");
  execFileSync("tar", ["-czf", archive, "-C", payloadTree(root), BACKEND_PAYLOAD_ROOT]);
  return readFileSync(archive);
}
/** A home with a source-built Dure already installed: version `old`. */
export function homeWithOldInstall(home) {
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

// The subset of systemd's ExecStart syntax used here. Split the arguments
// before expanding the login shell, and reject any unescaped specifiers.
const runUnit = String.raw`import os, re, shlex, sys
with open(sys.argv[1]) as unit:
    command = next(line.removeprefix("ExecStart=") for line in unit if line.startswith("ExecStart="))
values = {"%s": os.environ["HOME"] + "/bin/login-shell", "%%": "%", "$$": "$", "\\\\": "\\"}
args = [re.sub(r"[$%\\].?", lambda m: values[m[0]], word) for word in shlex.split(command)]
os.execv(args[0], args)`;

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
  // macOS has no GNU timeout. Run the command without the Linux time limit.
  if (process.platform === "darwin") {
    writeFileSync(join(bin, "timeout"), '#!/bin/sh\nshift 5\nexec "$@"\n', { mode: 0o755 });
  }
  // Like fish, this login shell cannot run a POSIX shell loop.
  writeFileSync(
    join(bin, "login-shell"),
    `#!/bin/sh
[ "$#" = 2 ] && [ "$1" = -lc ] && [ "$2" = "exec ~/.local/bin/dure backend activate" ] || exit 64
echo "$2" >> "$HOME/login-commands"
exec /bin/sh -c "$2"
`,
    { mode: 0o755 },
  );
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
    python3 - "${units}/dure-backend.service" > "$HOME/service-log" 2>&1 <<'PY'
${runUnit}
PY
    status=$?
    echo "$status" > "$HOME/service-status"
    [ "$status" = 0 ] || { echo "Job for dure-backend.service failed." >&2; exit 1; }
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
export function hostHome(root, { system = "running", allowLingering = true, killUserProcesses = "no" } = {}) {
  const home = join(root, "home");
  mkdirSync(home);
  fakeSystemd(home, { system, allowLingering, killUserProcesses });
  if (!HAS_FLOCK) writeFileSync(join(home, "bin", "flock"), "#!/bin/sh\nexit 0\n", { mode: 0o755 });
  // The rests between activation tries, recorded instead of spent.
  writeFileSync(join(home, "bin", "sleep"), '#!/bin/sh\necho "$*" >> "$HOME/rests"\n', { mode: 0o755 });
  return home;
}

export function hostEnvironment(home) {
  return { PATH: `${join(home, "bin")}:${process.env.PATH}`, HOME: home, SHELL: "/bin/sh" };
}

/** The hosts a release's package is downloaded from: GitHub, and where it
 * redirects. */
const PACKAGE_HOSTS = Object.freeze(["github.com", "release-assets.githubusercontent.com"]);

/**
 * A server on this computer in place of GitHub's, over HTTPS with a
 * certificate of its own, which `respond(request, response)` answers. `home`
 * gets a `curl` that is this computer's own and reaches that server alone
 * under the names of `PACKAGE_HOSTS`. Resolves the `environment` that trusts
 * the certificate, and `close`.
 */
export async function packageServer(root, home, respond) {
  const [key, certificate] = [join(root, "server.key"), join(root, "server.crt")];
  execFileSync("openssl", [
    "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes", "-days", "2",
    "-subj", "/CN=dure-test", "-addext", `subjectAltName=${PACKAGE_HOSTS.map((host) => `DNS:${host}`).join(",")}`,
    "-keyout", key, "-out", certificate,
  ], { stdio: "ignore" });
  const server = createServer({ key: readFileSync(key), cert: readFileSync(certificate) }, respond);
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address();
  const curl = execFileSync("/bin/sh", ["-c", "command -v curl"], { encoding: "utf8" }).trim();
  const reached = PACKAGE_HOSTS.map((host) => `--connect-to ${host}:443:127.0.0.1:${port}`).join(" ");
  // -q counts only as the first argument.
  writeFileSync(
    join(home, "bin", "curl"),
    `#!/bin/sh\n[ "$1" = -q ] || exit 2\nshift\nexec ${curl} -q ${reached} "$@"\n`,
    { mode: 0o755 },
  );
  return {
    environment: { ...hostEnvironment(home), CURL_CA_BUNDLE: certificate },
    close: () => {
      server.closeAllConnections();
      return new Promise((resolve) => server.close(resolve));
    },
  };
}
