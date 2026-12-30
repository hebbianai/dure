#!/usr/bin/env node
// node scripts/qa/antigravity-background-work-smoke.mjs --bin DIR [--agy FILE] [--cases background,idle,rest] [--hooks-dir DIR]
// DIR for --bin contains dure-control-plane, hmux and hmux-runtime.
// Drives the real `agy` CLI in a disposable home against a local stand-in
// Gemini SSE server (no account sign-in or network needed).
// Verifies that:
//   - background: a turn that ends beside a running background command reports
//     `background_work: true`, refuses a quiescence-fenced stop so the command
//     survives, and starts its next turn promptly when a message is sent.
//   - idle: a turn that ends with nothing left running reports `waiting`,
//     accumulates semantic idle time, and starts its next turn on a message.
//   - rest: an idle agent goes to rest and wakes with its conversation intact,
//     both after a turn and after a resume before its first turn in the new
//     process (`source: process_lifecycle`, `semanticIdleMs: null`), while
//     unsent draft text keeps it awake.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { randomUUID } from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath, pathToFileURL } from "node:url";
import { parseArgs, promisify } from "node:util";

const execute = promisify(execFile);
const quoted = (value) => "'" + value.replaceAll("'", "'\\''") + "'";
const allCases = ["background", "idle", "rest"];
const repoRoot = fileURLToPath(new URL("../..", import.meta.url));

export function selectedCases(list) {
  if (list === undefined) return allCases;
  const selected = list.split(",").map((mode) => mode.trim()).filter(Boolean);
  assert.ok(selected.length > 0 && selected.every((mode) => allCases.includes(mode)),
    "Use any comma-separated combination of background, idle, rest");
  return selected;
}

async function until(read, timeout = 30_000, label = "evidence") {
  const end = Date.now() + timeout;
  do {
    const value = await read();
    if (value) return value;
    await sleep(300);
  } while (Date.now() < end);
  throw new Error(`Timed out waiting for ${label}`);
}

async function callFramedRuntime(runtimeBin, subcommand, payload, env, cwd) {
  const bytes = Buffer.from(JSON.stringify(payload));
  const frame = Buffer.alloc(4 + bytes.length);
  frame.writeUInt32BE(bytes.length);
  bytes.copy(frame, 4);
  return await new Promise((resolve, reject) => {
    const child = execFile(runtimeBin, ["--no-autostart", subcommand],
      { env, cwd, timeout: 15_000, maxBuffer: 1024 * 1024, encoding: "buffer" },
      (error, stdout) => {
        if (error) return reject(error);
        try {
          resolve(JSON.parse(stdout.subarray(4).toString("utf8")));
        } catch (parseError) {
          reject(parseError);
        }
      });
    child.stdin.on("error", reject);
    child.stdin.end(frame);
  });
}

function startStandInGeminiServer(state) {
  const server = http.createServer(async (req, res) => {
    try {
      let body = "";
      for await (const chunk of req) body += chunk;
      const parsed = JSON.parse(body);
      const contents = parsed.contents ?? [];
      const allParts = contents.flatMap((entry) => entry.parts ?? []);
      const userTexts = contents
        .filter((entry) => entry.role === "user")
        .flatMap((entry) => (entry.parts ?? []).filter((p) => typeof p.text === "string").map((p) => p.text));
      const fnResponses = allParts.filter((p) => p.functionResponse);
      const nonSystemUsers = userTexts.filter(
        (text) => !text.startsWith("The following is a <SYSTEM_MESSAGE>"),
      );
      const lastUser = nonSystemUsers.at(-1) ?? userTexts.at(-1) ?? "";
      const isTitleCall = req.url.includes("flash-lite");

      let part;
      if (isTitleCall) {
        part = { text: "QA Session Title" };
      } else {
        state.modelCalls.push({
          ts: Date.now(),
          fnResponses: fnResponses.length,
          lastUser: lastUser.slice(0, 160),
          userTexts,
        });
        if (lastUser.includes("Dure inbox message") || lastUser.includes("QA_FOLLOWUP_")) {
          state.followupModelCalls += 1;
          part = { text: "FOLLOWUP_TURN_OK" };
        } else if (state.mode === "background") {
          if (fnResponses.length === 0) {
            part = {
              functionCall: {
                name: "run_command",
                args: { CommandLine: "sleep 60", WaitMsBeforeAsync: 500, toolSummary: "Background wait command" },
              },
            };
          } else {
            part = { text: "BACKGROUND_STARTED_WAITING" };
          }
        } else {
          part = { text: "IDLE_TURN_DONE" };
        }
      }

      const chunk = {
        candidates: [{ content: { role: "model", parts: [part] }, finishReason: "STOP", index: 0 }],
        usageMetadata: { promptTokenCount: 10, candidatesTokenCount: 5, totalTokenCount: 15 },
      };
      if (req.url.includes("alt=sse") || req.url.includes("streamGenerateContent")) {
        res.writeHead(200, { "Content-Type": "text/event-stream" });
        res.end(`data: ${JSON.stringify(chunk)}\n\n`);
      } else {
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(JSON.stringify(chunk));
      }
    } catch (error) {
      state.serverError = String(error);
      res.writeHead(500);
      res.end();
    }
  });
  return server;
}

function installHookObserverPlugin(home, observerLog) {
  const dir = path.join(home, ".gemini/config/plugins/qa-observer-v1");
  fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
  const script = path.join(dir, "observe.mjs");
  fs.writeFileSync(
    script,
    `import fs from "node:fs";
try {
  const event = JSON.parse(fs.readFileSync(0, "utf8"));
  fs.appendFileSync(${JSON.stringify(observerLog)}, JSON.stringify({
    ts: Date.now(),
    hookEventName: event.hookEventName,
    fullyIdle: event.fullyIdle,
    terminationReason: event.terminationReason,
  }) + "\\n");
} catch {}
process.stdout.write("{}");
`,
    { mode: 0o700 },
  );
  const cmd = `${quoted(process.execPath)} ${quoted(script)}`;
  const handler = [{ type: "command", timeout: 5, command: cmd }];
  fs.writeFileSync(
    path.join(dir, "plugin.json"),
    JSON.stringify({ name: "qa-observer-v1", version: "1.0.0", description: "Disposable QA hook observer" }),
  );
  fs.writeFileSync(
    path.join(dir, "hooks.json"),
    JSON.stringify({
      "qa-observer-v1": {
        enabled: true,
        SessionStart: handler,
        PreInvocation: handler,
        PostToolUse: [{ matcher: "*", hooks: handler }],
        Stop: handler,
      },
    }),
  );
}

function installManagedHookOverrides(dureHome, channel, hooksDir, hmuxRuntimeBin) {
  const targets = [
    path.join(dureHome, "channels", channel, "managed-backend-hooks"),
    path.join(dureHome, "backend", "managed-backend-hooks"),
  ].filter((dir) => fs.existsSync(dir));
  assert.ok(targets.length > 0, "Expected backend managed-backend-hooks directory to be published");
  const runtimeLiteral = JSON.stringify(hmuxRuntimeBin);
  for (const dir of targets) {
    for (const file of ["managed-hook-report.mjs", "managed-antigravity-hook.mjs"]) {
      const source = path.join(hooksDir, file);
      if (!fs.existsSync(source)) continue;
      const content = fs.readFileSync(source, "utf8")
        .replace('"__DURE_HMUX_RUNTIME_EXECUTABLE__"', runtimeLiteral);
      fs.writeFileSync(path.join(dir, file), content, { mode: 0o600 });
    }
  }
}

async function resolveAgyBinary(explicitPath) {
  if (explicitPath) return fs.realpathSync(explicitPath);
  if (process.env.DURE_QA_AGY_BIN) return fs.realpathSync(process.env.DURE_QA_AGY_BIN);
  const { stdout } = await execute("/bin/sh", ["-lc", "command -v agy"]);
  return fs.realpathSync(stdout.trim());
}

async function runCase({ mode, binSource, agyBin, hooksDir }) {
  process.umask(0o077);
  // Keep the disposable root short so Unix domain sockets stay below macOS limits.
  const root = fs.realpathSync(fs.mkdtempSync("/tmp/dure-agy-bg-"));
  const home = path.join(root, "home");
  assert.notEqual(home, fs.realpathSync(os.homedir()));
  const work = path.join(root, "project");
  const discovery = path.join(root, "discovery");
  const dureHome = path.join(root, "dure");
  const bin = path.join(root, "bin");
  const commands = path.join(root, "commands");
  const agyCfg = path.join(home, ".gemini/antigravity-cli");
  const observerLog = path.join(root, "hooks.jsonl");
  const channel = "qa-agy-bg";

  for (const dir of [home, work, discovery, dureHome, bin, commands, agyCfg]) {
    fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
  }
  for (const name of ["dure-control-plane", "hmux", "hmux-runtime"]) {
    const dest = path.join(bin, name);
    fs.copyFileSync(path.join(binSource, name), dest, fs.constants.COPYFILE_FICLONE);
    fs.chmodSync(dest, 0o700);
  }

  const packagedDure = path.join(binSource, "dure.mjs");
  const packagedNode = path.join(binSource, "node");
  const usePackagedCli = fs.existsSync(packagedDure) && fs.existsSync(packagedNode);
  const cliRuntime = usePackagedCli ? packagedNode : process.execPath;
  const cliEntry = usePackagedCli ? packagedDure : path.join(repoRoot, "cli/dure.mjs");
  const cliLibRoot = usePackagedCli ? path.join(binSource, "lib") : path.join(repoRoot, "cli/lib");

  const { loadBackendProfiles } = await import(pathToFileURL(path.join(cliLibRoot, "backend-profiles.mjs")).href);
  const { performBackendProfileRequest } = await import(pathToFileURL(path.join(cliLibRoot, "backend-transport.mjs")).href);

  fs.writeFileSync(
    path.join(commands, "dure"),
    `#!/bin/sh\nexec ${quoted(cliRuntime)} ${quoted(cliEntry)} "$@"\n`,
    { mode: 0o700, flag: "wx" },
  );

  // Stand-in stable CLI runtime for dure-inbox-v2 plugin registration.
  const stableBin = path.join(home, ".local/share/hebbian-ide-cli/versions/qa/bin");
  fs.mkdirSync(stableBin, { recursive: true, mode: 0o700 });
  fs.writeFileSync(path.join(stableBin, "node"), `#!/bin/sh\nexec ${quoted(process.execPath)} "$@"\n`, { mode: 0o700 });
  fs.copyFileSync(path.join(bin, "dure-control-plane"), path.join(stableBin, "dure-control-plane"), fs.constants.COPYFILE_FICLONE);
  fs.chmodSync(path.join(stableBin, "dure-control-plane"), 0o700);
  fs.symlinkSync("versions/qa", path.join(home, ".local/share/hebbian-ide-cli/current"));

  installHookObserverPlugin(home, observerLog);

  const serverState = { mode, modelCalls: [], followupModelCalls: 0, serverError: null };
  const server = startStandInGeminiServer(serverState);
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const baseUrl = `http://127.0.0.1:${server.address().port}`;

  const agyWrapper = path.join(root, "agy");
  fs.writeFileSync(
    agyWrapper,
    `#!/bin/sh
test "$AGY_CLI_FORCE_FILE_TOKEN_STORAGE" = 1 || exit 1
export GEMINI_API_KEY="stand-in-key"
export GOOGLE_GEMINI_BASE_URL=${quoted(baseUrl)}
exec ${quoted(agyBin)} "$@"
`,
    { mode: 0o700, flag: "wx" },
  );

  const settings = {
    modelProvider: "gemini",
    colorScheme: "terminal",
    trustedWorkspaces: [work],
    permissions: { allow: ["command(sleep 60)"] },
  };
  fs.writeFileSync(path.join(agyCfg, "settings.json"), JSON.stringify(settings, null, 2) + "\n", { mode: 0o600 });

  const environment = {
    HOME: home,
    DURE_HOME: dureHome,
    DURE_ORCHESTRATION_HOME: dureHome,
    DURE_ANTIGRAVITY_CONFIG_DIR: home,
    AGY_CLI_FORCE_FILE_TOKEN_STORAGE: "1",
    GEMINI_API_KEY: "stand-in-key",
    GOOGLE_GEMINI_BASE_URL: baseUrl,
    DURE_APP_CHANNEL: channel,
    HMUX_DISCOVERY_ROOT: discovery,
    TMPDIR: root,
    PATH: [root, bin, path.dirname(process.execPath), "/usr/bin", "/bin", "/usr/sbin", "/sbin"].join(":"),
    SHELL: "/bin/bash",
    TERM: "xterm-256color",
    LANG: "en_US.UTF-8",
    DURE_CONTROL_PLANE_BIN: path.join(bin, "dure-control-plane"),
    DURE_HMUX_BIN: path.join(bin, "hmux"),
    DURE_HMUX_RUNTIME_BIN: path.join(bin, "hmux-runtime"),
  };
  fs.writeFileSync(path.join(home, ".bash_profile"), `export PATH=${quoted(environment.PATH)}\n`, { mode: 0o600 });

  const command = async (file, args) =>
    (await execute(file, args, { env: environment, cwd: work, maxBuffer: 8 * 1024 * 1024 })).stdout;
  const dure = async (...args) => JSON.parse(await command(path.join(commands, "dure"), [...args, "--json"]));

  let call;
  let agent;
  try {
    await command("git", ["init", "--quiet"]);
    await command("git", ["-c", "user.name=QA", "-c", "user.email=qa@example.test", "-c", "commit.gpgsign=false",
      "commit", "--allow-empty", "--quiet", "-m", "QA"]);
    await until(async () => {
      try {
        return await dure("projects", "register", "qa-agy-bg", "--path", work);
      } catch (error) {
        if (!error.stdout?.includes('"recovering"')) throw error;
        return false;
      }
    }, 30_000, "project registration");

    const profile = loadBackendProfiles({ environment }).profiles.find((entry) => entry.id === "local");
    assert.ok(profile, "local backend profile not found");
    call = async (operation, body) =>
      (await performBackendProfileRequest(profile, { operation, body: { schemaVersion: 1, ...body } }, { deadlineMs: 30_000 })).result;

    if (hooksDir) {
      installManagedHookOverrides(dureHome, channel, hooksDir, environment.DURE_HMUX_RUNTIME_BIN);
    }

    const { summary } = await dure("run", "--project", "qa-agy-bg", "--provider", "antigravity",
      "--runtime", "terminal", "--send-delivery", "inbox", "--no-parent",
      "--name", `qa-${mode}`, "--notify", "none", `Start ${mode} case`);
    agent = summary.agentId;
    assert.ok(agent);

    const inspectSession = async (preloadedRt) => {
      const rt = preloadedRt ?? (await dure("runtime", "get", agent)).result;
      if (rt.state !== "stable") return { rt, binding: null, runtimeWorkspaceId: null, shown: null, screen: [] };
      const { binding, runtimeWorkspaceId } = rt.receipt.authority.authority;
      const shown = JSON.parse(await command(environment.DURE_HMUX_BIN, [
        "--discovery-root", discovery, "--json", "session", "show", binding.sessionId, "--workspace", runtimeWorkspaceId,
      ]));
      const screen = JSON.parse(await command(environment.DURE_HMUX_BIN, [
        "--discovery-root", discovery, "--json", "read", binding.sessionId, "--workspace", runtimeWorkspaceId, "--lines", "35",
      ])).lines;
      return { rt, binding, runtimeWorkspaceId, shown, screen };
    };

    const sessionFence = async (sessionId) => {
      const listed = JSON.parse(await command(environment.DURE_HMUX_BIN, ["--discovery-root", discovery, "--json", "ls"]));
      const entry = listed.find((row) => row.session_id === sessionId);
      assert.ok(entry, `session ${sessionId} not found in hmux ls`);
      return entry;
    };

    const readHooks = () => (fs.existsSync(observerLog)
      ? fs.readFileSync(observerLog, "utf8").trim().split("\n").filter(Boolean).map(JSON.parse)
      : []);

    // Complete agy's first-run onboarding wizard in the fresh disposable home if shown.
    // Wait up to 20s for either the onboarding prompt or the first turn's model call
    // so slow cold starts do not exit the loop before "Finish setup" appears.
    for (let step = 0; step < 25 && serverState.modelCalls.length === 0; step += 1) {
      await sleep(800);
      const snap = await inspectSession();
      if (snap.shown?.agentRuntimeState?.program_status?.message !== "Finish setup") continue;
      const entry = await sessionFence(snap.binding.sessionId);
      const fence = Object.fromEntries(["workspace_id", "session_id", "runner_principal", "runner_instance",
        "channel_epoch", "host_instance_id", "terminal_epoch"].map((key) => [key, entry[key]]));
      const pressKey = (key) => command(environment.DURE_HMUX_BIN, [
        "--discovery-root", discovery, "command-input", "--target", snap.binding.sessionId,
        "--expected-fence-json", JSON.stringify(fence), "--key", key,
      ]);
      const screenText = snap.screen.join("\n");
      if (screenText.includes("Terms of Service")) {
        await pressKey("ArrowDown");
        await sleep(200);
        await pressKey("ArrowRight");
        await sleep(200);
        await pressKey("Enter");
      } else {
        await pressKey("Enter");
      }
    }

    // Wait for the first turn's Stop hook.
    await until(() => readHooks().some((hook) => hook.hookEventName === "Stop"), 30_000, `${mode}: first Stop hook`);
    await sleep(1500);

    const hooksAfterFirstTurn = readHooks();
    const firstStop = hooksAfterFirstTurn.find((hook) => hook.hookEventName === "Stop");
    assert.equal(firstStop.terminationReason, "NO_TOOL_CALL");
    assert.equal(firstStop.fullyIdle, mode !== "background", `${mode}: unexpected Stop.fullyIdle`);

    const settled = await inspectSession();
    const state = settled.shown.agentRuntimeState;
    assert.equal(state?.source, "provider_event", `${mode}: expected provider_event state`);
    assert.equal(state?.attention, "none");

    if (mode === "rest") {
      assert.equal(state.activity, "waiting", `rest: expected waiting (state=${JSON.stringify(state)})`);
      assert.notEqual(state.background_work, true, "rest: unexpected background_work");
      assert.equal(state.turn_completed_count, "1", "rest: expected turn_completed_count=1");
      assert.notEqual(settled.shown.semanticIdleMs, null, "rest: expected semanticIdleMs to start counting");

      const setIdlePolicy = async (policy) => {
        const current = await call("agent_runtime.idle.inspect", {});
        return await call("agent_runtime.idle.configure", {
          expectedRevision: current.policyRevision ?? 0,
          policy,
        });
      };

      // Phase 1: Restart with wakeAfterStop (no unread inbox messages) so agy resumes
      // `--conversation <id>` with source=process_lifecycle, turns=0, semanticIdleMs=null.
      await call("agent_runtime.hibernate", {
        agentId: agent,
        expectedSourceRevision: settled.rt.receipt.selectionRevision,
        wakeAfterStop: true,
      });
      const resumedSnap = await until(async () => {
        const snap = await inspectSession();
        const st = snap.shown?.agentRuntimeState;
        return st?.source === "process_lifecycle" && st?.program_status?.state === "idle" ? snap : null;
      }, 25_000, "rest: resumed before-first-report idle state");
      assert.equal(resumedSnap.shown.agentRuntimeState?.turn_completed_count, "0");
      assert.equal(resumedSnap.shown.semanticIdleMs, null);

      // Phase 2: Type an unsent draft, enable a 5s idle threshold, and confirm an actual
      // idle scan pass observes and protects the resumed agent for pending input.
      const draftText = "draft";
      const entry = await sessionFence(resumedSnap.binding.sessionId);
      const fence = Object.fromEntries(["workspace_id", "session_id", "runner_principal", "runner_instance",
        "channel_epoch", "host_instance_id", "terminal_epoch"].map((key) => [key, entry[key]]));
      await command(environment.DURE_HMUX_BIN, [
        "--discovery-root", discovery, "command-input", "--target", resumedSnap.binding.sessionId,
        "--expected-fence-json", JSON.stringify(fence), "--text", draftText,
      ]);
      await until(async () => (await inspectSession()).shown?.controllerInputPending === true,
        10_000, "rest: controllerInputPending=true after typing draft");

      const configuredForResume = await setIdlePolicy({ mode: "enabled", afterMs: 5000 });
      const protectedPass = await until(async () => {
        const idleStatus = await call("agent_runtime.idle.inspect", {});
        if (idleStatus.policyRevision !== configuredForResume.policyRevision || !idleStatus.observedAtMs) {
          return null;
        }
        const row = idleStatus.agents?.find((item) => item.agentId === agent);
        return row?.state === "protected" && row?.reasonCode === "hmux_controller_input_pending" ? row : null;
      }, 30_000, "rest: idle scan pass protecting agent with unsent draft");
      assert.equal(protectedPass.reasonCode, "hmux_controller_input_pending");
      const whileDrafting = (await dure("runtime", "get", agent)).result;
      assert.equal(whileDrafting.state, "stable",
        `rest: unsent draft must prevent idle rest (got ${JSON.stringify(whileDrafting)})`);

      // Erase the unsent draft and confirm the resumed before-first-turn agent now rests.
      for (let i = 0; i < draftText.length; i += 1) {
        await command(environment.DURE_HMUX_BIN, [
          "--discovery-root", discovery, "command-input", "--target", resumedSnap.binding.sessionId,
          "--expected-fence-json", JSON.stringify(fence), "--key", "Backspace",
        ]);
      }
      await until(async () => (await inspectSession()).shown?.controllerInputPending === false,
        10_000, "rest: controllerInputPending=false after erasing draft");

      const firstRest = await until(async () => {
        const rt = (await dure("runtime", "get", agent)).result;
        return rt.state === "transitioning" && rt.stage === "source_stopped" ? rt : null;
      }, 45_000, "rest: automatic idle rest of resumed before-first-turn agy");
      assert.equal(firstRest.deferredTarget?.state, "waiting", "rest: expected deferredTarget waiting");
      await setIdlePolicy({ mode: "disabled" });

      // Phase 3: Wake the rested before-first-turn agent via `dure send` and prove Turn 2
      // receives the Turn 1 conversation context.
      const send1 = await dure("send", agent, `QA_FOLLOWUP_REST_1_${randomUUID()}`);
      const deliveryTag1 = send1.receipt?.deliveries?.[0]?.receiptId?.replace(/^delivery-/, "").slice(0, 12);
      assert.ok(deliveryTag1, `rest: expected Turn 2 delivery receipt (${JSON.stringify(send1)})`);
      await until(() => serverState.followupModelCalls >= 1, 30_000, "rest: wake and Turn 2 model call");
      await until(
        () => readHooks().filter((hook) => hook.hookEventName === "Stop").length >= 2,
        20_000,
        "rest: Turn 2 Stop hook",
      );
      const turn2Call = serverState.modelCalls.at(-1);
      assert.ok(
        turn2Call.userTexts.some((text) => text.includes("Start rest case")),
        `rest: Turn 2 lost Turn 1 conversation context (${JSON.stringify(turn2Call.userTexts)})`,
      );
      assert.ok(
        turn2Call.userTexts.some((text) => text.includes(deliveryTag1)),
        `rest: Turn 2 missed its own inbox wake notice (${JSON.stringify(turn2Call.userTexts)})`,
      );
      await until(async () => {
        const snap = await inspectSession();
        return snap.shown?.agentRuntimeState?.turn_completed_count === "1"
          && snap.shown?.semanticIdleMs !== null ? snap : null;
      }, 20_000, "rest: post-turn semantic idle after Turn 2");

      // Phase 4: Re-enable the 5s idle threshold after Turn 2 -> goes to rest automatically
      // via semantic idle and wakes again with the full multi-turn conversation intact.
      await setIdlePolicy({ mode: "enabled", afterMs: 5000 });
      const secondRest = await until(async () => {
        const rt = (await dure("runtime", "get", agent)).result;
        return rt.state === "transitioning" && rt.stage === "source_stopped" ? rt : null;
      }, 45_000, "rest: automatic idle rest after Turn 2");
      assert.notEqual(secondRest.operationId, firstRest.operationId, "rest: expected a distinct rest operation");
      assert.equal(secondRest.deferredTarget?.state, "waiting");
      await setIdlePolicy({ mode: "disabled" });

      const send2 = await dure("send", agent, `QA_FOLLOWUP_REST_2_${randomUUID()}`);
      const deliveryTag2 = send2.receipt?.deliveries?.[0]?.receiptId?.replace(/^delivery-/, "").slice(0, 12);
      assert.ok(deliveryTag2, `rest: expected Turn 3 delivery receipt (${JSON.stringify(send2)})`);
      await until(() => serverState.followupModelCalls >= 2, 30_000, "rest: wake and Turn 3 model call");
      await until(
        () => readHooks().filter((hook) => hook.hookEventName === "Stop").length >= 3,
        20_000,
        "rest: Turn 3 Stop hook",
      );
      const turn3Call = serverState.modelCalls.at(-1);
      assert.ok(
        turn3Call.userTexts.some((text) => text.includes("Start rest case")),
        `rest: Turn 3 lost Turn 1 conversation context (${JSON.stringify(turn3Call.userTexts)})`,
      );
      assert.ok(
        turn3Call.userTexts.some((text) => text.includes(deliveryTag1)),
        `rest: Turn 3 lost Turn 2 conversation context (${JSON.stringify(turn3Call.userTexts)})`,
      );
      assert.ok(
        turn3Call.userTexts.filter((text) => text.includes("Dure inbox message:")).length >= 2,
        `rest: Turn 3 missed its second inbox wake notice (${JSON.stringify(turn3Call.userTexts)})`,
      );
    } else if (mode === "background") {
      assert.equal(state.activity, "working", "background: Host should project working beside background_work");
      assert.equal(
        state.background_work,
        true,
        `background: Host missed background_work=true (state=${JSON.stringify(state)})`,
      );
      assert.equal(settled.shown.semanticIdleMs, null, "background: semanticIdleMs must stay null while task runs");

      // Quiescence-fenced stop (used by idle restarts and account switches) must
      // stay refused so the running background command is protected.
      const entry = await sessionFence(settled.binding.sessionId);
      const conversationId = settled.shown.providerConversationIdentity?.conversation_id;
      assert.ok(conversationId, "background: expected providerConversationIdentity.conversation_id");
      const stopReply = await callFramedRuntime(
        environment.DURE_HMUX_RUNTIME_BIN,
        "internal-hmux-managed-stop",
        {
          schema: "hmux-managed-stop-v1",
          schemaVersion: 5,
          stopId: `qa-bg-protect-${randomUUID()}`,
          sessionId: settled.binding.sessionId,
          workspaceId: settled.runtimeWorkspaceId,
          expectedRunnerPrincipal: entry.runner_principal,
          expectedRunnerInstance: entry.runner_instance,
          expectedChannelEpoch: Number(entry.channel_epoch),
          expectedHostInstanceId: entry.host_instance_id,
          expectedTerminalEpoch: entry.terminal_epoch,
          expectedQuiescence: {
            terminalEpoch: state.terminal_epoch,
            runtimeRevision: Number(state.revision),
            observedThroughOutputSeq: Number(settled.shown.sequenceThrough ?? state.observed_through_output_seq),
          },
          expectedConversation: {
            providerId: "antigravity",
            conversationId,
          },
        },
        environment,
        work,
      );
      assert.equal(stopReply.state, "refused", `background: quiescent stop must be refused (${JSON.stringify(stopReply)})`);
      assert.ok(
        ["hmux_managed_stop_refused", "hmux_managed_stop_unavailable"].includes(stopReply.payload?.code),
        `background: unexpected stop refusal code (${JSON.stringify(stopReply)})`,
      );
    } else {
      assert.equal(state.activity, "waiting", `idle: expected waiting (state=${JSON.stringify(state)})`);
      assert.notEqual(state.background_work, true, "idle: unexpected background_work");
      assert.equal(state.turn_completed_count, "1", "idle: expected turn_completed_count=1");
      assert.notEqual(settled.shown.semanticIdleMs, null, "idle: expected semanticIdleMs to start counting");
    }

    if (mode !== "rest") {
      // Send a durable inbox message and verify the wake triggers immediately and starts the next turn.
      const marker = `QA_FOLLOWUP_${randomUUID()}`;
      const sendReply = await dure("send", agent, marker);
      const wake = sendReply.receipt?.deliveries?.[0]?.wake;
      assert.equal(
        wake?.state,
        "triggered",
        `${mode}: expected immediate wake, got ${JSON.stringify(wake)} (diagnostic=${JSON.stringify(sendReply.diagnostic)})`,
      );

      await until(() => serverState.followupModelCalls >= 1, 15_000, `${mode}: follow-up turn model call`);
      await until(
        () => readHooks().filter((hook) => hook.hookEventName === "Stop").length >= 2,
        15_000,
        `${mode}: second Stop hook`,
      );
      await sleep(1000);

      const afterFollowup = await inspectSession();
      if (mode === "background") {
        assert.equal(afterFollowup.shown.agentRuntimeState?.background_work, true,
          "background: background_work must remain true while sleep 60 still runs");
        assert.equal(afterFollowup.shown.semanticIdleMs, null);
      } else {
        assert.equal(afterFollowup.shown.agentRuntimeState?.activity, "waiting");
        assert.equal(afterFollowup.shown.agentRuntimeState?.turn_completed_count, "2");
      }
    }

    // Confirm Dure's Antigravity lifecycle hook logged no report failures.
    const logDir = path.join(home, ".gemini/antigravity-cli/log");
    if (fs.existsSync(logDir)) {
      for (const file of fs.readdirSync(logDir)) {
        const text = fs.readFileSync(path.join(logDir, file), "utf8");
        assert.doesNotMatch(
          text,
          /Dure Antigravity lifecycle: lifecycle report failed/u,
          `${mode}: lifecycle hook reported an error in ${file}`,
        );
      }
    }
    assert.equal(serverState.serverError, null, `stand-in server error: ${serverState.serverError}`);
    console.log(`${mode} PASS`);
  } finally {
    if (agent) await dure("stop", agent, "--keep").catch(() => {});
    if (call) await call("backend.shutdown", { schemaVersion: 2, mode: "stop" }).catch(() => {});
    server.close();
    fs.rmSync(root, { recursive: true, force: true });
  }
}

async function main() {
  const { values } = parseArgs({
    options: {
      bin: { type: "string" },
      agy: { type: "string" },
      cases: { type: "string" },
      "hooks-dir": { type: "string" },
    },
  });
  assert.ok(values.bin, "Pass --bin DIR containing dure-control-plane, hmux and hmux-runtime");
  const binSource = fs.realpathSync(values.bin);
  const agyBin = await resolveAgyBinary(values.agy);
  const hooksDir = values["hooks-dir"] ? fs.realpathSync(values["hooks-dir"]) : undefined;
  const cases = selectedCases(values.cases);

  let ok = true;
  for (const mode of cases) {
    try {
      await runCase({ mode, binSource, agyBin, hooksDir });
    } catch (error) {
      ok = false;
      console.error(`${mode} FAIL: ${error.message}`);
    }
  }
  if (!ok) process.exitCode = 1;
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  main().catch((error) => {
    console.error(`QA setup failed: ${error.message}`);
    process.exitCode = 1;
  });
}
