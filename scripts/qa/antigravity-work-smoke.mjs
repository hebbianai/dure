#!/usr/bin/env node
// node scripts/qa/antigravity-work-smoke.mjs --bin DIR --agy FILE --home DIR [--cases resume,burst,question]
// node scripts/qa/antigravity-work-smoke.mjs --bin DIR --check-storage
// DIR for --bin contains dure-control-plane, hmux and hmux-runtime.
// Use a dedicated, signed-in QA home with onboarding complete and no
// settings.json or .bash_profile. Never pass a personal home.
// --check-storage creates an empty home and runs only the stand-in.
// Only synthetic markers and pass/fail leave the disposable environment.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { randomUUID } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath, pathToFileURL } from "node:url";
import { parseArgs, promisify } from "node:util";
import { loadBackendProfiles } from "../../cli/lib/backend-profiles.mjs";
import { performBackendProfileRequest } from "../../cli/lib/backend-transport.mjs";

const cases = ["burst", "resume", "question"];

export function selectedCases(list) {
  if (list === undefined) return cases;
  const selected = list.split(",").map((mode) => mode.trim());
  assert.ok(selected.every((mode) => cases.includes(mode)), "Use burst, resume or question");
  return selected;
}

async function until(read, timeout = 120_000) {
  const end = Date.now() + timeout;
  do {
    const value = await read();
    if (value) return value;
    await sleep(500);
  } while (Date.now() < end);
  throw new Error("Timed out waiting for evidence");
}

function received(rows, words) {
  return rows.flatMap((row, index) => {
    if (row.type !== "USER_INPUT" || row.source !== "USER_EXPLICIT" || row.status !== "DONE") return [];
    const body = row.content?.split("</USER_REQUEST>")[0] ?? "";
    return body.split(/\r?\n/u).flatMap((line) => {
      const word = line.startsWith("> ") ? line.slice(2) : "";
      return words.includes(word) ? [{ word, index }] : [];
    });
  });
}

export async function exerciseWork(program, print, settle = sleep, selected = cases) {
  let ok = true;
  for (const [index, mode] of selected.entries()) {
    const words = [1, 2, 3].map((n) => `qa-${randomUUID()}-${n}`);
    let stage = "launch";
    try {
      const run = await program.start(mode, index + 1);
      stage = "program state";
      await until(() => run.ready());
      stage = "Work submissions";
      for (const word of words) await run.post(word);
      const held = mode === "question";
      await until(() => run.wakes(words, held ? "queued_until_next_turn" : "triggered"), 25_000);
      assert.deepEqual(received(run.rows(), words), []);
      if (held) {
        stage = "question unchanged";
        await settle(4000);
        assert.ok(await run.ready());
        assert.ok(await run.wakes(words, "queued_until_next_turn"));
        assert.deepEqual(received(run.rows(), words), []);
      } else {
        assert.ok(!run.finished());
        const offset = run.rows().length;
        if (mode === "resume") {
          stage = "stop before the next step";
          await run.stop();
          assert.deepEqual(received(run.rows(), words), []);
          assert.ok(!run.finished());
          stage = "resume the same conversation";
          await run.resume();
        } else {
          stage = "uninterrupted command";
          await until(() => run.finished());
        }
        stage = "provider record";
        await until(() => received(run.rows(), words).length >= 3);
        const beforeLast = run.lastStarted() === undefined;
        await settle(5000);
        const rows = run.rows();
        const inputs = received(rows, words);
        assert.deepEqual(inputs.map(({ word }) => word), words);
        if (!beforeLast) {
          assert.ok(Date.parse(rows[inputs[2].index].created_at) < run.lastStarted());
        }
        if (mode === "burst") {
          const step = rows.slice(Math.max(0, offset - 1), inputs[0].index);
          assert.ok(step.some((row) => row.type === "GENERIC" && row.status === "DONE"));
          assert.ok(!rows.slice(offset, inputs[2].index).some((row) => row.type === "PLANNER_RESPONSE"));
        }
      }
      stage = "cleanup";
      await run.stop();
      print(`${mode} PASS`);
    } catch {
      ok = false;
      print(`${mode} FAIL during ${stage}`);
      await program.stop().catch(() => {});
    }
  }
  return ok;
}

const quoted = (value) => "'" + value.replaceAll("'", "'\\''") + "'";

export function projectSettings(work, command) {
  return {
    trustedWorkspaces: [work],
    permissions: { allow: [`command(./${command})`] },
  };
}

function prepareProject(work, home, root, agy, environment) {
  const configuration = path.join(home, ".gemini/antigravity-cli");
  assert.equal(fs.realpathSync(configuration), configuration);
  const command = `qa-wait-${randomUUID()}`;
  // Each command finishes inside the ten-second foreground window.
  fs.writeFileSync(path.join(work, command),
    '#!/bin/sh\nset -eu\ncase "$1" in *[!a-z0-9-]*) exit 1;; qa-burst-[0-9]*-[123]|qa-resume-[0-9]*-[123]) ;; *) exit 1;; esac\ntouch "$1-start"\nsleep 8\ntouch "$1-done"\n',
    { mode: 0o700, flag: "wx" });
  const entry = path.join(root, "agy");
  // This guard runs even on version checks. A missing storage flag must
  // never result in starting the real program against the system keychain.
  const program = agy ?? path.join(root, "stand-in");
  if (!agy) {
    const conversationId = randomUUID();
    const hook = (hookEventName) => quoted(JSON.stringify({ conversationId, hookEventName }));
    fs.writeFileSync(program, `#!/bin/sh
case "$1" in --version|-v) echo "agy 1.6.4"; exit 0;; esac
test -t 0 && test -n "$HMUX_SESSION_ID" && test -n "$HMUX_WORKSPACE_ID" || exit 1
test "$AGY_CLI_FORCE_FILE_TOKEN_STORAGE" = 1 || exit 1
printf 'file-only' > ${quoted(path.join(root, "observed"))}
if test -n "\${DURE_ANTIGRAVITY_ORCHESTRATION_V2:-\${DURE_ANTIGRAVITY_ORCHESTRATION:-}}"; then
  touch ${quoted(path.join(root, "integration"))}
fi
printf '%s' ${hook("SessionStart")} | node "$DURE_ANTIGRAVITY_HOOK_V2_PATH" >/dev/null
printf '%s' ${hook("PreInvocation")} | node "$DURE_ANTIGRAVITY_HOOK_V2_PATH" >/dev/null
exec sleep 120
`, { mode: 0o700, flag: "wx" });
  }
  fs.writeFileSync(entry, `#!/bin/sh
test "$AGY_CLI_FORCE_FILE_TOKEN_STORAGE" = 1 || exit 1
exec ${quoted(program)} "$@"
`, { mode: 0o700, flag: "wx" });
  const profile = path.join(home, ".bash_profile");
  const contents = `export PATH=${quoted(environment.PATH)}\n`;
  fs.writeFileSync(profile, contents, { mode: 0o600, flag: "wx" });
  const settings = path.join(configuration, "settings.json");
  const data = JSON.stringify(projectSettings(work, command), null, 2) + "\n";
  function cleanup() {
    if (fs.readFileSync(profile, "utf8") === contents) fs.unlinkSync(profile);
    if (fs.existsSync(settings) && fs.readFileSync(settings, "utf8") === data) fs.unlinkSync(settings);
  }
  try {
    fs.writeFileSync(settings, data, { mode: 0o600, flag: "wx" });
  } catch (error) {
    fs.unlinkSync(profile);
    throw error;
  }
  return { command, cleanup };
}

export function prepareProbeHome(home) {
  const cache = path.join(home, ".gemini/antigravity-cli/cache");
  fs.mkdirSync(cache, { recursive: true });
  fs.writeFileSync(path.join(cache, "onboarding.json"), JSON.stringify({ onboardingComplete: true }), { flag: "wx" });
}

async function main() {
  const { values } = parseArgs({ options: {
    home: { type: "string" }, bin: { type: "string" }, agy: { type: "string" },
    cases: { type: "string" },
    "check-storage": { type: "boolean" },
  } });
  const probe = values["check-storage"];
  if (probe) assert.ok(!values.home && !values.agy && values.cases === undefined);
  const selected = selectedCases(values.cases);
  const source = fs.realpathSync(values.bin);
  const agy = probe ? undefined : fs.realpathSync(values.agy);
  process.umask(0o077);
  // Keep the local backend socket below the macOS path limit.
  const root = fs.realpathSync(fs.mkdtempSync("/tmp/dure-work-"));
  const home = probe ? path.join(root, "home") : fs.realpathSync(values.home);
  if (probe) prepareProbeHome(home);
  assert.notEqual(home, fs.realpathSync(os.homedir()));
  assert.ok(!fs.existsSync(path.join(home, ".dure")), "Use a clean QA home");
  const work = path.join(root, "project");
  const discovery = path.join(root, "discovery");
  const dureHome = path.join(root, "dure");
  // A managed session resolves the agent's dure command beside the
  // backend's bin directory. Assemble that layout only in this run.
  const bin = path.join(root, "bin");
  const commands = path.join(root, "commands");
  for (const directory of [work, discovery, dureHome, bin, commands]) fs.mkdirSync(directory);
  for (const name of ["dure-control-plane", "hmux", "hmux-runtime"]) {
    const file = path.join(bin, name);
    fs.copyFileSync(path.join(source, name), file, fs.constants.COPYFILE_FICLONE);
    fs.chmodSync(file, 0o700);
  }
  const cli = fileURLToPath(new URL("../../cli/dure.mjs", import.meta.url));
  fs.writeFileSync(path.join(commands, "dure"),
    `#!/bin/sh\nexec ${quoted(process.execPath)} ${quoted(cli)} "$@"\n`, { mode: 0o700, flag: "wx" });

  const environment = {
    HOME: home, DURE_HOME: dureHome, DURE_ORCHESTRATION_HOME: dureHome, DURE_ANTIGRAVITY_CONFIG_DIR: home,
    AGY_CLI_FORCE_FILE_TOKEN_STORAGE: "1",
    DURE_APP_CHANNEL: "qa-work", HMUX_DISCOVERY_ROOT: discovery, TMPDIR: root,
    PATH: [root, bin, path.dirname(process.execPath), "/usr/bin", "/bin", "/usr/sbin", "/sbin"].join(":"),
    SHELL: "/bin/bash", TERM: "xterm-256color", LANG: "en_US.UTF-8",
    DURE_CONTROL_PLANE_BIN: path.join(bin, "dure-control-plane"),
    DURE_HMUX_BIN: path.join(bin, "hmux"), DURE_HMUX_RUNTIME_BIN: path.join(bin, "hmux-runtime"),
  };
  // The provider only installs its inbox beside a user-owned stable CLI
  // runtime. Never replace an existing installation.
  const share = path.join(home, ".local/share");
  fs.mkdirSync(share, { recursive: true, mode: 0o700 });
  assert.equal(fs.realpathSync(share), share);
  const stable = path.join(share, "hebbian-ide-cli");
  fs.mkdirSync(stable, { mode: 0o700 });
  const runtime = path.join(stable, "versions/qa/bin");
  fs.mkdirSync(runtime, { recursive: true, mode: 0o700 });
  fs.writeFileSync(path.join(runtime, "node"), `#!/bin/sh\nexec ${quoted(process.execPath)} "$@"\n`,
    { mode: 0o700, flag: "wx" });
  fs.copyFileSync(path.join(bin, "dure-control-plane"), path.join(runtime, "dure-control-plane"), fs.constants.COPYFILE_FICLONE);
  fs.chmodSync(path.join(runtime, "dure-control-plane"), 0o700);
  fs.symlinkSync("versions/qa", path.join(stable, "current"));
  const prepared = prepareProject(work, home, root, agy, environment);
  try {
    await exerciseHost({ root, environment, work, home, discovery, dureHome, probe, prepared, selected });
  } finally {
    prepared.cleanup();
    fs.rmSync(stable, { recursive: true, force: true });
  }
  fs.rmSync(root, { recursive: true, force: true });
  if (probe) console.log("Host stand-in PASS with AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1 and a Work delivery");
}

async function exerciseHost({ root, environment, work, home, discovery, dureHome, probe, prepared, selected }) {
  const execute = promisify(execFile);
  const command = async (file, args) => (await execute(file, args, { env: environment, cwd: work,
    maxBuffer: 8 * 1024 * 1024 })).stdout;
  const dure = async (...args) => {
    try {
      return JSON.parse(await command(path.join(root, "commands/dure"), [...args, "--json"]));
    } catch (error) {
      if (probe) {
        const code = error.stdout?.match(/"code"\s*:\s*"([a-z_]+)"/u)?.[1] ?? "unavailable";
        console.error(`Stand-in failed at ${args[0]} (${code})`);
      }
      throw error;
    }
  };
  const show = async (agent) => {
    const { binding, runtimeWorkspaceId } = (await dure("runtime", "get", agent)).result.receipt.authority.authority;
    return JSON.parse(await command(environment.DURE_HMUX_BIN, [
      "--discovery-root", discovery, "--json", "session", "show", binding.sessionId, "--workspace", runtimeWorkspaceId,
    ]));
  };
  const executable = await command(environment.SHELL, ["-lc", "command -v agy"]);
  assert.equal(executable.trim(), path.join(root, "agy"));
  await command("git", ["init", "--quiet"]);
  await command("git", ["-c", "user.name=QA", "-c", "user.email=qa@example.test", "-c", "commit.gpgsign=false",
    "commit", "--allow-empty", "--quiet", "-m", "QA"]);
  await until(async () => {
    try {
      return await dure("projects", "register", "qa-work", "--path", work);
    } catch (error) {
      if (!error.stdout?.includes('"recovering"')) throw error;
      return false;
    }
  });
  const profile = loadBackendProfiles({ environment }).profiles.find((entry) => entry.id === "local");
  assert.ok(profile);
  const call = async (operation, body) => (await performBackendProfileRequest(profile, {
    operation, body: { schemaVersion: 1, ...body },
  }, { deadlineMs: 30_000 })).result;
  const team = async (change) => (await call("team.personal_command", { command: change })).reply;
  let agent;
  const stop = async () => {
    if (agent) await dure("stop", agent, "--keep");
    agent = undefined;
  };
  let db;
  try {
    const { DatabaseSync } = await import("node:sqlite");
    await call("team.personal_switch", { on: true });
    db = new DatabaseSync(path.join(dureHome, "backend/application-state.sqlite3"), { readOnly: true });
    const receipts = db.prepare(`SELECT json_extract(d.delivery_json, '$.receipt.wake.state') AS state
      FROM workflow_interactions i JOIN workflow_interaction_events e ON e.authority_key=i.authority_key
        AND json_extract(e.event_json, '$.kind.interactionId')=i.interaction_id
      JOIN workflow_interaction_deliveries d ON d.authority_key=e.authority_key AND d.event_cursor=e.cursor
      WHERE instr(i.record_json, ?) > 0`);
    const start = async (mode, index = 1) => {
      const name = `${mode}-${index}`;
      const marker = `qa-${name}`;
      const prompt = mode === "question"
        ? "Use your interactive question tool to ask me to choose tea or coffee. Keep the question open until I answer."
        : [
          "Run these three foreground commands in order, one tool call at a time.",
          "Set WaitMsBeforeAsync to 10000 and wait for each command to finish. Do not combine them.",
          ...[1, 2, 3].map((step) => `./${prepared.command} ${marker}-${step}`),
          "Then report the result. Do not run any other command.",
        ].join("\n");
      const { summary } = await dure("run", "--project", "qa-work", "--provider", "antigravity",
        "--runtime", "terminal", "--send-delivery", "inbox", "--no-parent", "--name", name, "--notify", "none", prompt);
      agent = summary.agentId;
      assert.ok(agent);
      const { principal } = await team({ do: "register_agent", agent, managers: [] });
      const { id } = await team({ do: "open_dm", with: principal });
      const post = (body) => team({ do: "post", conversation: id, body, clientId: randomUUID() });
      if (probe) {
        await until(() => fs.existsSync(path.join(root, "observed")), 15_000);
        assert.equal(fs.readFileSync(path.join(root, "observed"), "utf8"), "file-only");
        assert.equal((await show(agent)).health, "healthy");
        assert.ok(fs.existsSync(path.join(home, ".gemini/config/plugins/dure-inbox-v2")));
        assert.ok(fs.existsSync(path.join(root, "integration")));
        await until(async () => (await show(agent)).providerConversationIdentity?.conversation_id, 30_000);
        console.log("Host reports the stand-in conversation with its inbox plugin");
        const word = `qa-${randomUUID()}`;
        await post(word);
        try {
          await until(() => receipts.all(word).length === 1, 30_000);
        } catch (error) {
          for (const table of ["workflow_interaction_authorities", "workflow_interactions", "workflow_interaction_deliveries"]) {
            const { count } = db.prepare(`SELECT COUNT(*) AS count FROM ${table}`).get();
            console.error(`Stand-in ${table} count ${count}`);
          }
          throw error;
        }
        console.log("One Work message has one delivery row");
        return;
      }
      const identity = async () => (await show(agent)).providerConversationIdentity?.conversation_id;
      const conversation = await until(identity);
      assert.match(conversation, /^[a-zA-Z0-9_-]+$/u);
      const log = path.join(home, ".gemini/antigravity-cli/brain", conversation, ".system_generated/logs/transcript_full.jsonl");
      const finished = () => fs.existsSync(path.join(work, `${marker}-1-done`));
      return {
        ready: async () => {
          const state = (await show(agent)).agentRuntimeState;
          if (mode === "question") return state?.attention === "input_required" || state?.program_status?.blocked_kind === "question";
          return state?.activity === "working" && fs.existsSync(path.join(work, `${marker}-1-start`)) && !finished();
        },
        finished, stop,
        post,
        lastStarted: () => fs.statSync(path.join(work, `${marker}-3-start`), { throwIfNoEntry: false })?.birthtimeMs,
        wakes: (words, expected) => words.every((word) => {
          const rows = receipts.all(word);
          return rows.length === 1 && rows[0].state === expected;
        }),
        rows: () => fs.readFileSync(log, "utf8").split("\n").slice(0, -1).filter(Boolean).map((row) => JSON.parse(row)),
        resume: async () => {
          agent = summary.agentId;
          await dure("runs", "resume", agent, "--confirm-restart");
          await until(async () => (await identity()) === conversation);
        },
      };
    };
    if (probe) {
      await start("storage");
    } else if (!await exerciseWork({ start, stop }, console.log, sleep, selected)) process.exitCode = 1;
  } finally {
    db?.close();
    try {
      await stop();
    } finally {
      await call("backend.shutdown", { schemaVersion: 2, mode: "stop" });
    }
  }
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  main().catch((error) => {
    if (process.argv.includes("--check-storage")) {
      const line = error.stack?.match(/antigravity-work-smoke\.mjs:(\d+)/u)?.[1];
      const code = /^[A-Za-z_]+$/u.test(error.code ?? "") ? error.code : "failed";
      console.error(`Stand-in ${code} at line ${line ?? "unknown"}`);
    }
    console.error("QA setup or cleanup failed. Check the build and the dedicated QA home.");
    process.exitCode = 1;
  });
}
