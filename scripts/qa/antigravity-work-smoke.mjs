#!/usr/bin/env node
// node scripts/qa/antigravity-work-smoke.mjs --bin DIR --agy FILE --home DIR
// DIR for --bin contains dure-control-plane, hmux and hmux-runtime.
// Use a dedicated, signed-in QA home, prepared for the program to run a
// harmless shell command in a fresh project. Never pass a personal home.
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
    return words.filter((word) => body.includes(`> ${word}\n`)).map((word) => ({ word, index }));
  });
}

export async function exerciseWork(program, print, settle = sleep) {
  let ok = true;
  for (const mode of cases) {
    const words = [1, 2, 3].map((n) => `qa-${randomUUID()}-${n}`);
    let stage = "launch";
    try {
      const run = await program.start(mode);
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
        await settle(5000);
        const rows = run.rows();
        const inputs = received(rows, words);
        assert.deepEqual(inputs.map(({ word }) => word), words);
        assert.equal(new Set(inputs.map(({ index }) => index)).size, 3);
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

async function main() {
  const { values } = parseArgs({ options: {
    home: { type: "string" }, bin: { type: "string" }, agy: { type: "string" },
  } });
  const home = fs.realpathSync(values.home);
  const bin = fs.realpathSync(values.bin);
  const agy = fs.realpathSync(values.agy);
  assert.notEqual(home, fs.realpathSync(os.homedir()));
  assert.ok(!fs.existsSync(path.join(home, ".dure")), "Use a clean QA home");
  assert.ok(fs.statSync(path.join(home, ".gemini")).isDirectory());
  process.umask(0o077);
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-work-"));
  const work = path.join(root, "project");
  const discovery = path.join(root, "discovery");
  const dureHome = path.join(root, "dure");
  for (const directory of [work, discovery, dureHome]) fs.mkdirSync(directory);
  fs.symlinkSync(agy, path.join(root, "agy"));
  const environment = {
    HOME: home, DURE_HOME: dureHome, DURE_ANTIGRAVITY_CONFIG_DIR: home,
    DURE_APP_CHANNEL: "qa-work", HMUX_DISCOVERY_ROOT: discovery, TMPDIR: root,
    PATH: [root, bin, path.dirname(process.execPath), "/usr/bin", "/bin", "/usr/sbin", "/sbin"].join(":"),
    SHELL: "/bin/sh", TERM: "xterm-256color", LANG: "en_US.UTF-8",
    DURE_CONTROL_PLANE_BIN: path.join(bin, "dure-control-plane"),
    DURE_HMUX_BIN: path.join(bin, "hmux"), DURE_HMUX_RUNTIME_BIN: path.join(bin, "hmux-runtime"),
  };
  const execute = promisify(execFile);
  const command = async (file, args) => (await execute(file, args, { env: environment, cwd: work,
    maxBuffer: 8 * 1024 * 1024 })).stdout;
  const cli = fileURLToPath(new URL("../../cli/dure.mjs", import.meta.url));
  const dure = async (...args) => JSON.parse(await command(process.execPath, [cli, ...args, "--json"]));
  const show = async (agent) => {
    const { binding, runtimeWorkspaceId } = (await dure("runtime", "get", agent)).result.receipt.authority.authority;
    return JSON.parse(await command(environment.DURE_HMUX_BIN, [
      "--discovery-root", discovery, "--json", "session", "show", binding.sessionId, "--workspace", runtimeWorkspaceId,
    ]));
  };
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
    const start = async (mode) => {
      const marker = `qa-${mode}-${randomUUID()}`;
      const prompt = mode === "question"
        ? "Use your interactive question tool to ask me to choose tea or coffee. Keep the question open until I answer."
        : `Run exactly this single foreground command and wait for it to finish without backgrounding it.\ntouch ${marker}-start && sleep 45 && touch ${marker}-done\nThen report the result. Do not run any other command.`;
      const { summary } = await dure("run", "--project", "qa-work", "--provider", "antigravity",
        "--runtime", "terminal", "--send-delivery", "inbox", "--no-parent", "--name", mode, "--notify", "none", prompt);
      agent = summary.agentId;
      assert.ok(agent);
      const { principal } = await team({ do: "register_agent", agent, managers: [] });
      const { id } = await team({ do: "open_dm", with: principal });
      const identity = async () => (await show(agent)).providerConversationIdentity?.conversation_id;
      const conversation = await until(identity);
      assert.match(conversation, /^[a-zA-Z0-9_-]+$/u);
      const log = path.join(home, ".gemini/antigravity-cli/brain", conversation, ".system_generated/logs/transcript_full.jsonl");
      const finished = () => fs.existsSync(path.join(work, `${marker}-done`));
      return {
        ready: async () => {
          const state = (await show(agent)).agentRuntimeState;
          if (mode === "question") return state?.attention === "input_required" || state?.program_status?.blocked_kind === "question";
          return state?.activity === "working" && fs.existsSync(path.join(work, `${marker}-start`)) && !finished();
        },
        finished, stop,
        post: (body) => team({ do: "post", conversation: id, body, clientId: randomUUID() }),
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
    if (!await exerciseWork({ start, stop }, console.log)) process.exitCode = 1;
  } finally {
    db?.close();
    try {
      await stop();
    } finally {
      await call("backend.shutdown", { schemaVersion: 2, mode: "stop" });
    }
    fs.rmSync(root, { recursive: true, force: true });
  }
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  main().catch(() => {
    console.error("QA setup or cleanup failed. Check the build and the dedicated QA home.");
    process.exitCode = 1;
  });
}
