// A server with a Dure backend and a computer that removes it, in temporary
// folders: the host's scripts run in a real shell with the server's home, the
// removal itself with real files and real releases. Only SSH, the backend's
// answers, systemd and the process table are stand-ins.

import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, renameSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { removalVoice, removeBackendHere } from "../../cli/lib/backend-remove-here.mjs";
import { HOST_RELEASES_SCRIPT } from "../../cli/lib/backend-remove-host.mjs";
import { removalToken, removeBackend } from "../../cli/lib/backend-remove-run.mjs";
import { stopsDigest } from "../../cli/lib/backend-stops.mjs";
import { planBackendRemoval } from "../../cli/lib/backend-remove.mjs";
import { installedReleaseStore, listInstalledReleases } from "../../cli/lib/installed-releases.mjs";
import { mutateOrchestrationIntegrations } from "../../cli/lib/orchestration-integration.mjs";
import { CAPABILITIES, GENERATION, writeComputer } from "./backend-remove-server.mjs";
import { writeInstalledRelease } from "./installed-release-fixture.mjs";

const CLI = fileURLToPath(new URL("../../cli/dure.mjs", import.meta.url));
const NO_STOPS = { schedules: [], phones: [], teams: [] };

/** Every path under `root`, with its mode and content. */
export const tree = (root) =>
  readdirSync(root, { recursive: true }).map(String).filter((name) => !name.includes(".overlay-locks")).sort().map((name) => {
    const stat = lstatSync(join(root, name));
    return [name, stat.mode & 0o7777, stat.isFile() ? readFileSync(join(root, name), "utf8") : null];
  });

/** A server as an install and an update leave it, with a person's own things
 * beside Dure's, and its backend. `answers` is what that says by operation. */
export function removalServer(roots, { answers = {}, processes = {}, sessions = {} } = {}) {
  const home = realpathSync(mkdtempSync(join(tmpdir(), "dure-remove-server-")));
  roots.push(home);
  const at = (path) => join(home, path);
  const file = (path, text = "", mode = 0o600) => {
    mkdirSync(dirname(at(path)), { recursive: true });
    writeFileSync(at(path), text, { mode });
  };
  const installRoot = at(".local/share/hebbian-ide-cli");
  // A control plane that says the backend has stopped, unless `held` is there,
  // and that no older one is in its way, unless `previous` says so.
  const controlPlane = `case "$1" in
previous-backend) cat '${at("previous")}' 2>/dev/null || echo '{"state":"none"}';;
await-generation-stopped) [ ! -e '${at("held")}' ];;
*) exit 3;;
esac
`;
  const [old, current] = ["0.2.4", "0.2.5"].map((version) => writeInstalledRelease(installRoot, version, { controlPlane }));
  symlinkSync(`versions/${current}`, join(installRoot, "current"));
  file(".local/share/hebbian-ide-cli/launcher/dure.mjs");
  mkdirSync(join(installRoot, "bin"));
  symlinkSync(join(installRoot, "launcher/dure.mjs"), join(installRoot, "bin/dure"));
  mkdirSync(at(".local/bin"));
  symlinkSync(join(installRoot, "launcher/dure.mjs"), at(".local/bin/dure"));
  symlinkSync("/usr/bin/true", at(".local/bin/hebbian-ide"));
  file(".config/systemd/user/dure-backend.service", "[Unit]");
  mkdirSync(at(".config/systemd/user/default.target.wants"));
  symlinkSync("../dure-backend.service", at(".config/systemd/user/default.target.wants/dure-backend.service"));
  file(".config/systemd/user/dure-backend.service.d/mine.conf", "[Service]");
  file(".dure/backend-profiles.json", JSON.stringify({
    schemaVersion: 1, kind: "dure.backend_profiles",
    profiles: [{
      id: "local", default: true,
      transport: { kind: "local", endpoint: { kind: "unix_socket", path: at(".dure/backend/control-plane.sock") } },
      auth: { kind: "peer" }, trust: { kind: "local_peer" },
      expected: {
        backendId: "dure-local", generation: GENERATION,
        protocol: { minimum: { major: 1, minor: 0 }, maximum: { major: 1, minor: 0 } }, capabilities: [],
      },
      deadlineMs: 10_000,
    }],
  }));
  file(".dure/backend/control-plane.json", "{}");
  file(".dure/backend/backend.start.lock");
  file(".dure/backend/application-state.sqlite3", "history");
  file(".dure/runtimes/claude-code/runtime.js", "runtime");
  file(".dure/managed-backend-hooks/managed-pi-extension.mjs", `"${join(installRoot, "versions", old)}"`);
  file(".dure/managed-claude-backend-hook.sh", "hook");
  file(".gemini/config/plugins/dure-lifecycle-v2/plugin.json", "{}");
  file(".gemini/settings.json", JSON.stringify({
    theme: "mine", hooks: { SessionStart: [{ hooks: [{ type: "command", command: "dure checkpoint --hook-json" }] }] },
  }));
  file(".claude.json", JSON.stringify({ mcpServers: { mine: { command: "mine" } } }));
  file(".codex/config.toml", 'model = "m"\n');
  file("work/shop/file.txt", "mine");
  mutateOrchestrationIntegrations({
    cliScriptPath: CLI, channel: "test", homeDirectory: home, global: true, approval: true, action: "install",
  });

  const asked = [];
  const steps = [];
  const systemd = [];
  const state = { runs: true };
  const request = async (_profile, { operation, body }) => {
    if (!state.runs) throw Object.assign(new Error("gone"), { code: "backend_transport_unavailable" });
    asked.push(operation);
    const given = { ...ANSWERS, ...answers }[operation];
    const result = typeof given === "function" ? await given(body) : given;
    if (operation === "backend.shutdown") state.runs = false;
    return { result, backend: { capabilities: CAPABILITIES } };
  };
  const environment = { HOME: home, DURE_HOME: at(".dure"), PATH: "/usr/bin:/bin" };
  const store = () => installedReleaseStore({ cliScriptPath: join(installRoot, "current/bin/dure.mjs"), environment, platform: "linux" });
  const machineUse = () => ({ processes, sessions });
  const bin = join(home, "stand-ins");
  const standIns = { flock: "exit 0", uname: "echo Linux", loginctl: "exit 1", systemctl: "exit 1" };
  mkdirSync(bin);
  for (const [name, does] of Object.entries(standIns)) {
    writeFileSync(join(bin, name), `#!/bin/sh\n${does}\n`);
    chmodSync(join(bin, name), 0o755);
  }
  return {
    home, installRoot, old, current, asked, steps, systemd, state, answers, at, file, request, machineUse, store,
    left: () => readdirSync(home, { recursive: true }).map(String),
    /** `script` in the server's own shell. */
    /** The backend starts again, at the same generation. */
    start: () => {
      const descriptor = at(".dure/backend/control-plane.json");
      writeFileSync(`${descriptor}.new`, "{}");
      renameSync(`${descriptor}.new`, descriptor);
      state.runs = true;
    },
    sh: (script, shell = "/bin/sh") =>
      spawnSync(shell, ["-s"], { input: script, env: { HOME: home, PATH: `${bin}:/usr/bin:/bin` } }),
    remove: ({ onStep, releases, ...more } = {}) =>
      removeBackendHere({
        cliScriptPath: CLI, channel: "test", generation: GENERATION, stops: stopsDigest(NO_STOPS), environment, store: store(), request,
        onStep: async (step) => {
          steps.push(step);
          await onStep?.(step);
        },
        wait: async () => {},
        // Never the systemd of whoever runs this test.
        systemd: (words) => systemd.push(words.join(" ")),
        // Nothing is starting, so there is nothing to wait for.
        releases: { machineUse, letStartsFinish: () => {}, ...releases },
        platform: "linux",
        ...more,
      }),
  };
}

/** What a backend with nothing to stop answers. */
const ANSWERS = {
  "backend.ping": { schemaVersion: 1, status: "ready" },
  "sessions.list": { schemaVersion: 1, complete: true, sessions: [] },
  "schedule.list": { schemaVersion: 1, complete: true, schedules: [] },
  "phone_hub.devices": { schemaVersion: 1, devices: [] },
  "phone_hub.team_list": { schemaVersion: 1, organizations: [] },
  "phone_hub.status": { schemaVersion: 1, features: ["host_off.v1"], untoldPhones: [] },
  "phone_hub.disable": { untoldPhones: [] },
  "storage.inspect": { schemaVersion: 1, repositories: [] },
  "backend.shutdown": { status: "stopping" },
};

/** A computer whose profiles `build` and `build-2` reach the server `there`.
 * `during` hears each script's title before it runs, and `removal` is what
 * `there.remove` gets. */
export function removingComputer(roots, there, { during = () => {}, removal = {} } = {}) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "dure-remove-computer-")));
  roots.push(root);
  writeComputer(root);
  const ran = [];
  const exchange = ({ status, stdout }) =>
    status === 0 ? { kind: "success", stdout } : { kind: "nonzero", code: status, stdout };
  const isUsable = () => existsSync(join(there.installRoot, "current/bin/dure.mjs"));
  const sshExchange = async (argv, input) => {
    if (argv.at(-1) === "/bin/sh -s") {
      const script = input.toString("utf8");
      const title = script.split("\n")[0].replace("# dure-backend-remove ", "");
      ran.push(title);
      await during(title);
      if (script === HOST_RELEASES_SCRIPT && isUsable()) {
        // The stand-in release is no program that could list them itself.
        const listed = listInstalledReleases(there.store(), { machineUse: there.machineUse });
        return { kind: "success", stdout: Buffer.from(`releases=${JSON.stringify({ kind: "dure.releases", ...listed })}\n`) };
      }
      if (title === "run") {
        // What the script does before it starts the release, then that release.
        const before = script.replace(/\n"\$root\/current\/bin\/dure" [^\n]*\n[\s\S]*$/, "\nexit 0\n");
        const prepared = there.sh(before);
        if (prepared.status !== 0 || !isUsable()) return exchange({ status: prepared.status || 127, stdout: Buffer.from("") });
        return exchange(await spoken(there, removal));
      }
      return exchange(there.sh(script));
    }
    const asked = JSON.parse(input.toString("utf8"));
    const answer = await there.request(null, asked).then(({ result }) => ({ result }), () => ({
      error: { code: "backend_unavailable", message: "refused" },
    }));
    return { kind: "success", stdout: Buffer.from(JSON.stringify({
      schemaVersion: 1, apiVersion: "dure.backend-transport/v1", requestId: asked.requestId,
      kind: answer.error ? "dure.backend.error" : "dure.backend.response",
      backend: {
        id: "dure-local", generation: GENERATION, protocol: { major: 1, minor: 0 }, observedAtMs: Date.now(), capabilities: CAPABILITIES,
      },
      ...answer,
    })) };
  };
  const given = { environment: { HOME: root, DURE_HOME: root }, sshExchange };
  const plan = async (profileId = "build") => {
    const report = await planBackendRemoval({ profileId }, given);
    return { ...report, token: removalToken(report) };
  };
  return {
    root, ran, plan,
    carryOut: (token, profileId = "build") => removeBackend({ profileId, token }, given),
    /** Looks at the plan and carries it out, as a person does once more. */
    again: async () => {
      const report = await plan();
      return report.token === null ? report : removeBackend({ profileId: "build", token: report.token }, given);
    },
    profiles: () => JSON.parse(readFileSync(join(root, "backend-profiles.json"), "utf8")).profiles.map(({ id }) => id),
  };
}

/** The removal on the server as its command says it, a line at a time. */
async function spoken(there, removal) {
  const said = [];
  const voice = removalVoice({
    on: () => {},
    write: (line, done) => {
      said.push(line);
      done();
    },
  });
  let status = 0;
  try {
    const { onStep, ...more } = removal;
    const report = await there.remove({
      ...more,
      onStep: async (step) => {
        await voice.onStep(step);
        await onStep?.(step);
      },
    });
    await voice.say({ kind: "dure.backend.remove_here", ...report });
  } catch (error) {
    if (error.killed) return { status: 255, stdout: Buffer.from(said.join("")) };
    status = 1;
    await voice.say({ kind: "dure.backend.remove_here.error", error: { code: error.code ?? "backend_remove_failed", message: error.message } });
  }
  return { status, stdout: Buffer.from(said.join("")) };
}
