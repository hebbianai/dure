import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { builtPrograms } from "../lib/cargo-tests.mjs";

export async function run(executable, arguments_, options = {}) {
  const child = spawn(executable, arguments_, { stdio: ["ignore", "pipe", "inherit"], ...options });
  let output = "";
  child.stdout.on("data", (chunk) => { output += chunk; });
  const code = await new Promise((resolve, reject) => {
    child.once("error", reject);
    child.once("close", resolve);
  });
  assert.equal(code, 0, `${path.basename(executable)} failed:\n${output}`);
  return output;
}

export async function cargoArtifacts(arguments_, { kind = "cli" } = {}) {
  const output = await run(process.execPath, ["scripts/run-with-build-storage.mjs", kind, "--", "cargo", ...arguments_, "--message-format=json"]);
  return builtPrograms(output);
}

export async function cargoArtifact(arguments_, targetName, options) {
  const artifacts = (await cargoArtifacts(arguments_, options))
    .filter((event) => event.target.name === targetName);
  assert(artifacts.length, `Cargo did not publish ${targetName}`);
  return artifacts.at(-1).executable;
}

/**
 * The provider's program that `variable` names, or `release` from npm, such as
 * `name@1.2.3`, installed below `root`. None of its install scripts run.
 */
export async function providerProgram(variable, { release, program, root }) {
  if (process.env[variable]) return fs.realpathSync(process.env[variable]);
  const folder = path.join(root, "provider");
  fs.mkdirSync(folder, { mode: 0o700 });
  await run("npm", ["install", "--prefix", folder, "--ignore-scripts", "--no-audit", "--no-fund", release]);
  return fs.realpathSync(path.join(folder, "node_modules", program));
}

/** The control plane and its library's test program: those the environment names, or built here. */
export async function controlPlanePrograms() {
  const backend = ["--locked", "--manifest-path", "crates/dure-app/Cargo.toml", "--package", "dure-control-plane"];
  return {
    test: process.env.DURE_QA_CONTROL_PLANE_TEST_BINARY
      ?? await cargoArtifact(["test", ...backend, "--lib", "--features", "test-service", "--no-run"], "dure_control_plane"),
    controlPlane: process.env.DURE_QA_CONTROL_PLANE_BIN
      ?? await cargoArtifact(["build", ...backend, "--bin", "dure-control-plane"], "dure-control-plane"),
  };
}

export async function submitGuardedText(command, target, text) {
  // Without the guard, command-input waits for the paste receipt before sending Enter.
  const { receipt } = await command(["command-input", ...target, "--text", text, "--submit", "--draft-guard-wait-ms", "5000"]);
  assert.equal(receipt.atomic, true, "text and Enter must share one guarded Host transaction");
  assert.equal(receipt.draftGuarded, true);
  assert.equal(receipt.text.state, "written_to_pty");
  assert.equal(receipt.submit.state, "written_to_pty");
  assert.equal(receipt.submit.recordId, receipt.text.recordId);
}

/** Exercise a sender's paste and Enter against the model, including a queued turn. */
export async function checkSubmittedMessages({ command, session, fence, waitFor, modelRequests, prompt, advanceModel, largeOnly, duringWork = "DURE_DURING_WORK", waitsForEditor = false, idleEditor, reportsFocus = true, multilineLong = false }) {
  const target = ["--target", session.session_id, "--expected-fence-json", JSON.stringify(fence)];
  const start = modelRequests.length;
  const expected = [];
  const send = async (text) => {
    expected.push(text);
    await submitGuardedText(command, target, text);
  };
  const finish = async () => {
    await advanceModel();
    if (idleEditor) return waitFor(idleEditor, "idle editor after the model reply");
    await waitFor(async () => {
      const { agentRuntimeState } = await command(["session", "show", session.session_id]);
      return agentRuntimeState?.activity === "waiting" && agentRuntimeState.attention === "none";
    }, "idle after the model reply");
  };

  // A readline provider reopens its editor only after the answer. Hold
  // the answer across the start of the next transaction, then let it finish.
  const sendDuringReply = async (text) => {
    if (waitsForEditor) {
      await Promise.all([send(text), delay(450).then(advanceModel)]);
    } else {
      await send(text);
      await advanceModel();
    }
  };
  if (largeOnly) {
    await send(largeOnly.padEnd(3000, "x"));
    await finish();
  } else {
    await send("DURE_SHORT");
    await finish();
    await send("DURE_SEVEN\nsecond\nthird\nfourth\nfifth\nsixth\nseventh");
    await finish();
    // Cline clips long single lines. Five lines make a verifiable paste label.
    const long = (prefix, length) => (multilineLong ? prefix + "\n2\n3\n4\n" : prefix).padEnd(length, "x");
    await send(long("DURE_LONG_", 600));
    await waitFor(() => modelRequests.length === start + expected.length, "long message held at the model");
    await sendDuringReply(duringWork);
    await finish();
    if (reportsFocus) await command(["send-keys", ...target, "--literal", "\x1b[O"]);
    await send("DURE_UNFOCUSED");
    await finish();
    if (reportsFocus) await command(["send-keys", ...target, "--literal", "\x1b[I"]);

    await send(long("DURE_LARGE_", 3000));
    await finish();
    await send("DURE_ELEVEN\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11");
    await finish();
    if (waitsForEditor) {
      await Promise.all([send("DURE_PAIR_FIRST"), delay(50).then(() => sendDuringReply("DURE_PAIR_SECOND"))]);
    } else {
      await Promise.all([send("DURE_PAIR_FIRST"), delay(50).then(() => send("DURE_PAIR_SECOND"))]);
      await advanceModel();
    }
    await finish();
  }

  // Count only the newest user input in each request. The rest is replayed history.
  assert.deepEqual(modelRequests.slice(start).map(prompt), expected,
    "the model must receive each whole message once in its own turn");
}
