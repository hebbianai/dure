import assert from "node:assert/strict";
import { execFile, execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { prepareGeminiExtension } from "../../crates/dure-app/resources/managed-gemini-extension.mjs";
import { normalizeGeminiReport } from "../../crates/dure-app/resources/managed-gemini-hook.mjs";

const conversation = "905bbb07-fb59-4cde-b9ae-ed4af5368299";
const fence = Object.fromEntries(["WORKSPACE_ID", "SESSION_ID", "RUNNER_PRINCIPAL", "RUNNER_INSTANCE",
  "CHANNEL_EPOCH", "HOST_INSTANCE_ID", "TERMINAL_EPOCH"].map((key) => [`HMUX_${key}`, `fixture-${key}`]));
const event = (name, fields = {}) => ({ session_id: conversation,
  timestamp: "2026-09-14T10:00:00.000Z", hook_event_name: name, ...fields });
function fixture(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-gemini-hook-test-"));
  t.after(() => fs.rmSync(root, { recursive: true }));
  return root;
}

test("extension publication preserves settings, history, enablement and other extensions", (t) => {
  const root = fixture(t);
  const environment = { HOME: "/untouched-home", GEMINI_CLI_HOME: root,
    GEMINI_CLI_SYSTEM_DEFAULTS_PATH: path.join(root, "system-defaults.json") };
  const originals = {
    "system-defaults.json": '// policy\n{"security":{"folderTrust":{"enabled":true}}}',
    ".gemini/settings.json": '// user hooks\n{"hooks":{"BeforeAgent":[]}}',
    ".gemini/extensions/extension-enablement.json": '{"dure-lifecycle-v1":{"overrides":["!*"]}}',
    ".gemini/extensions/user-extension/gemini-extension.json": '{"name":"user-extension","version":"1"}',
    ".gemini/tmp/history.jsonl": '{"sessionId":"untouched"}',
  };
  for (const [relative, contents] of Object.entries(originals)) {
    fs.mkdirSync(path.dirname(path.join(root, relative)), { recursive: true, mode: 0o700 });
    fs.writeFileSync(path.join(root, relative), contents);
  }
  const before = { ...environment };
  assert.equal(prepareGeminiExtension(root, environment), path.join(root, "managed-gemini-hook.mjs"));
  prepareGeminiExtension(root, environment);
  assert.deepEqual(environment, before);
  for (const [relative, contents] of Object.entries(originals)) {
    assert.equal(fs.readFileSync(path.join(root, relative), "utf8"), contents);
  }
  const hooks = JSON.parse(fs.readFileSync(path.join(root, ".gemini/extensions/dure-lifecycle-v1/hooks/hooks.json"))).hooks;
  assert.equal(hooks.BeforeAgent.length, 1);
  assert.equal(execFileSync("/bin/sh", ["-c", hooks.BeforeAgent[0].hooks[0].command],
    { env: { PATH: process.env.PATH }, encoding: "utf8" }), "{}", "ordinary Gemini has no Dure reporter");
});

test("Dure channels select their own reporter without modifying the shared extension", (t) => {
  const root = fixture(t);
  const first = path.join(root, "channel-one"); const second = path.join(root, "channel-two");
  for (const directory of [first, second]) fs.mkdirSync(directory, { mode: 0o700 });
  const environment = { HOME: root };
  const firstReporter = prepareGeminiExtension(first, environment);
  const extensionPath = path.join(root, ".gemini/extensions/dure-lifecycle-v1/hooks/hooks.json");
  const original = fs.readFileSync(extensionPath, "utf8");
  const secondReporter = prepareGeminiExtension(second, environment);
  assert.equal(fs.readFileSync(extensionPath, "utf8"), original);
  const command = JSON.parse(original).hooks.BeforeAgent[0].hooks[0].command;
  for (const [reporter, value] of [[firstReporter, "one"], [secondReporter, "two"]]) {
    fs.writeFileSync(reporter, `process.stdout.write(JSON.stringify({ channel: ${JSON.stringify(value)} }));`);
    assert.deepEqual(JSON.parse(execFileSync("/bin/sh", ["-c", command], {
      env: { PATH: process.env.PATH, DURE_GEMINI_HOOK_PATH: reporter }, encoding: "utf8",
    })), { channel: value });
  }
});

test("simultaneous first launches publish one complete extension", async (t) => {
  const root = fixture(t);
  const launches = Array.from({ length: 8 }, (_, index) => {
    const control = path.join(root, `channel-${index}`);
    fs.mkdirSync(control, { mode: 0o700 });
    fs.copyFileSync(new URL("../../crates/dure-app/resources/managed-hook-extension.mjs", import.meta.url), path.join(control, "managed-hook-extension.mjs"));
    const entrypoint = path.join(control, "managed-gemini-extension.mjs");
    fs.copyFileSync(new URL("../../crates/dure-app/resources/managed-gemini-extension.mjs", import.meta.url), entrypoint);
    return new Promise((resolve, reject) => execFile(process.execPath, [entrypoint], {
      env: { HOME: root, GEMINI_CLI_HOME: root },
    }, (error, stdout) => error ? reject(error) : resolve(stdout)));
  });
  const reporters = await Promise.all(launches);
  assert.equal(new Set(reporters).size, 8);
  prepareGeminiExtension(root, { HOME: root });
  assert.deepEqual(fs.readdirSync(path.join(root, ".gemini")), ["extensions"]);
});

test("preparation refuses conflicting, symlinked or nonprivate managed artifacts", (t) => {
  const root = fixture(t);
  const environment = { HOME: root };
  prepareGeminiExtension(root, environment);
  const extension = path.join(root, ".gemini/extensions/dure-lifecycle-v1");
  const manifest = path.join(extension, "gemini-extension.json");
  const original = fs.readFileSync(manifest, "utf8");
  fs.chmodSync(manifest, 0o644);
  assert.throws(() => prepareGeminiExtension(root, environment));
  fs.chmodSync(manifest, 0o600); fs.writeFileSync(manifest, "{}");
  assert.throws(() => prepareGeminiExtension(root, environment));
  assert.equal(fs.readFileSync(manifest, "utf8"), "{}");
  fs.unlinkSync(manifest); fs.symlinkSync(path.join(root, "missing-target"), manifest);
  assert.throws(() => prepareGeminiExtension(root, environment));
  fs.unlinkSync(manifest); fs.writeFileSync(manifest, original, { mode: 0o600 });
  fs.writeFileSync(path.join(extension, "user-data"), "preserve");
  assert.throws(() => prepareGeminiExtension(root, environment));
  assert.equal(fs.readFileSync(path.join(extension, "user-data"), "utf8"), "preserve");
});

function launchFixture(t) {
  const root = fixture(t);
  const control = path.join(root, "control");
  const extensions = path.join(root, ".gemini/extensions");
  const provider = path.join(root, "Gemini 'CLI'");
  fs.mkdirSync(control, { mode: 0o700 });
  for (const file of ["managed-hook-extension.mjs", "managed-gemini-extension.mjs"]) {
    fs.copyFileSync(new URL(`../../crates/dure-app/resources/${file}`, import.meta.url), path.join(control, file));
  }
  fs.writeFileSync(provider, `#!/bin/sh
[ "$#" = 1 ] && [ "$1" = --version ] || exit 2
case "$VERSION" in
  failed) echo 0.60.0; echo failed >&2; exit 1 ;;
  timeout) exec sleep 20 ;;
  *) echo "$VERSION" ;;
esac
`, { mode: 0o700 });
  const launch = (version) => {
    const result = spawnSync(process.execPath, [path.join(control, "managed-gemini-extension.mjs"), provider], {
      env: { PATH: process.env.PATH, GEMINI_CLI_HOME: root, VERSION: version },
      encoding: "utf8", timeout: 20000,
    });
    assert.equal(result.status, 0, result.error?.message ?? result.stderr);
    assert.equal(result.stderr, "");
    return result.stdout;
  };
  const status = (version) => execFileSync(process.execPath, [
    path.join(control, "managed-gemini-extension.mjs"), "--status", provider, control,
  ], { env: { PATH: process.env.PATH, HOME: root, VERSION: version }, encoding: "utf8" });
  return { root, control, extensions, launch, status, first: path.join(extensions, "dure-lifecycle-v1"),
    second: path.join(extensions, "dure-lifecycle-v2"), source: path.join(control, "gemini-extensions/dure-lifecycle-v2") };
}

test("the backend sees each missing Gemini home without writing into it", (t) => {
  const { root, control, first, second, source, status, launch } = launchFixture(t);
  const named = path.join(control, "accounts/gemini-work");
  fs.mkdirSync(named, { recursive: true, mode: 0o700 });
  fs.symlinkSync(root, path.join(control, "accounts/gemini-link"));
  assert.deepEqual(JSON.parse(status("0.74.0")), []);
  for (const version of ["failed", "unknown"]) assert.equal(JSON.parse(status(version)), null);
  assert(!fs.existsSync(first));
  const missing = (version) => JSON.parse(status(version));
  assert.deepEqual(missing("0.74.1"), [root, named]);
  assert(fs.existsSync(source));
  assert(!fs.existsSync(path.join(root, ".gemini")));
  assert.deepEqual(fs.readdirSync(named), []);
  assert.equal(launch("0.74.0"), "v1");
  assert.deepEqual(missing("0.74.1-preview.0"), [root, named]);
  const register = (directory, mode) => {
    const file = path.join(directory, ".gemini-extension-install.json");
    fs.writeFileSync(file, "{}");
    if (mode !== undefined) fs.chmodSync(file, mode);
  };
  register(first, 0o644);
  assert.deepEqual(missing("1.0.0"), [named]);
  fs.rmSync(first, { recursive: true });
  fs.cpSync(source, second, { recursive: true });
  assert.deepEqual(missing("0.74.1"), [root, named]);
  register(second);
  assert.deepEqual(missing("0.74.1"), [named]);
  const linkedGemini = path.join(control, "accounts/gemini-linked-root");
  fs.mkdirSync(linkedGemini, { recursive: true, mode: 0o700 });
  const targetDir = path.join(control, "linked-target");
  fs.mkdirSync(targetDir, { recursive: true, mode: 0o700 });
  fs.symlinkSync(targetDir, path.join(linkedGemini, ".gemini"));
  const linkedExt = path.join(control, "accounts/gemini-linked-ext");
  fs.mkdirSync(path.join(linkedExt, ".gemini"), { recursive: true, mode: 0o700 });
  fs.symlinkSync(targetDir, path.join(linkedExt, ".gemini/extensions"));
  assert.deepEqual(missing("0.74.1"), [named]);
});

test("only Gemini versions through 0.74.0 get the original copied extension", (t) => {
  const { launch, first, root, control } = launchFixture(t);
  for (const version of ["0.60.0", "0.74.0", "gemini v0.74.0-preview.1"]) {
    assert.equal(launch(version), "v1");
    const digest = (file) => createHash("sha256").update(fs.readFileSync(path.join(first, file))).digest("hex");
    assert.equal(digest("gemini-extension.json"), "59cc3e2195710fa66bb38f5e6a4487622aecf8b2bbcdb97a37d39451de01b7e5");
    assert.equal(digest("hooks/hooks.json"), "2d4fbf48f187f619c463e8d8ef24ec68343ab7781ea978c69e2206db95052a3e");
  }
  assert.equal(prepareGeminiExtension(control, { HOME: root }, "0.74.1"), undefined);
  assert(!fs.existsSync(first));
});

test("Gemini 0.74.1 and later only get an installable source outside Gemini's home", (t) => {
  const { launch, source, extensions } = launchFixture(t);
  for (const version of ["0.74.1", "v0.74.1", "gemini 0.74.1", "0.74.1-preview.0", "0.75.0", "1.0.0"]) {
    assert.equal(launch(version), "", version);
    assert(!fs.existsSync(extensions));
  }
  assert.deepEqual(fs.readdirSync(source, { recursive: true }).sort(), ["gemini-extension.json", "hooks", "hooks/hooks.json"]);
  assert.deepEqual(JSON.parse(fs.readFileSync(path.join(source, "gemini-extension.json"))),
    { name: "dure-lifecycle-v2", version: "2.0.0" });
});

test("an unknown Gemini version neither publishes nor removes the legacy copy", (t) => {
  const { launch, extensions, first } = launchFixture(t);
  for (const version of ["", "unavailable", "0.60", "error 0.60.0", "0.60.0.1", "failed", "timeout"]) {
    assert.equal(launch(version), "", version);
    assert(!fs.existsSync(extensions));
  }
  assert.equal(launch("0.74.0"), "v1");
  assert.equal(launch("failed"), "");
  assert(fs.existsSync(first));
});

test("upgrading removes only a pristine v1 and leaves modified and registered folders in place", (t) => {
  const { first, launch, extensions } = launchFixture(t);
  const manifest = path.join(first, "gemini-extension.json");
  const marker = path.join(first, ".gemini-extension-install.json");
  assert.equal(launch("0.74.0"), "v1");
  const settings = path.join(extensions, "../settings.json");
  fs.writeFileSync(settings, "// user settings\n{}");
  assert.equal(launch("0.74.1"), "");
  assert.deepEqual(fs.readdirSync(extensions), []);
  assert.equal(launch("0.74.0"), "v1");
  const original = fs.readFileSync(manifest);
  fs.writeFileSync(manifest, "mine");
  const unchanged = (expected) => {
    const before = fs.statSync(first, { bigint: true }).ctimeNs;
    assert.equal(launch("0.74.1"), expected);
    assert.equal(fs.statSync(first, { bigint: true }).ctimeNs, before);
  };
  unchanged("");
  assert.equal(fs.readFileSync(manifest, "utf8"), "mine");
  fs.writeFileSync(marker, "{}", { mode: 0o644 });
  fs.chmodSync(marker, 0o644);
  unchanged("");
  fs.writeFileSync(manifest, original);
  fs.chmodSync(marker, 0o664);
  unchanged("");
  fs.chmodSync(marker, 0o644);
  unchanged("v1");
  assert.equal(fs.readFileSync(marker, "utf8"), "{}");
  assert.equal(fs.readFileSync(settings, "utf8"), "// user settings\n{}");
  fs.unlinkSync(marker);
  fs.symlinkSync(settings, marker);
  unchanged("");
});

test("cleanup does not follow a linked Gemini directory to a different home", (t) => {
  const { root, launch, first } = launchFixture(t);
  assert.equal(launch("0.74.0"), "v1");
  fs.renameSync(path.join(root, ".gemini"), path.join(root, "other"));
  fs.symlinkSync("other", path.join(root, ".gemini"));
  assert.equal(launch("0.74.1"), "");
  assert(fs.existsSync(first));
});

test("Gemini's user-owned v2 under umask 0002 is recognized but unsafe entries are rejected", (t) => {
  const { root, control, second, source, launch, extensions } = launchFixture(t);
  assert.equal(launch("0.74.1"), "");
  fs.cpSync(source, second, { recursive: true });
  const marker = path.join(second, ".gemini-extension-install.json");
  fs.writeFileSync(marker, "{}");
  const directories = [path.dirname(extensions), extensions, second, path.join(second, "hooks")];
  const files = [marker, path.join(second, "gemini-extension.json"), path.join(second, "hooks/hooks.json")];
  for (const directory of directories) fs.chmodSync(directory, 0o775);
  for (const file of files) fs.chmodSync(file, 0o664);
  assert.equal(launch("0.74.1"), "v2");
  for (const entry of [...directories, ...files]) {
    const mode = fs.statSync(entry).mode;
    fs.chmodSync(entry, mode | 0o002);
    assert.equal(launch("0.74.1"), "", entry);
    fs.chmodSync(entry, mode);
  }
  const lstat = fs.lstatSync;
  for (const entry of [...directories, ...files]) {
    const ownership = t.mock.method(fs, "lstatSync", (file, ...args) => {
      const stat = lstat(file, ...args);
      if (file === entry) stat.uid += 1;
      return stat;
    });
    assert.equal(prepareGeminiExtension(control, { HOME: root }, "0.74.1"), undefined, entry);
    ownership.mock.restore();
  }
  fs.unlinkSync(marker);
  fs.symlinkSync(files[1], marker);
  assert.equal(launch("0.74.1"), "");
});

test("a Gemini-installed v2 and a legacy channel report each event only once", (t) => {
  const { first, second, source, launch, root, control, extensions } = launchFixture(t);
  assert.equal(launch("0.74.1"), "");
  fs.cpSync(source, second, { recursive: true });
  for (const dir of [path.dirname(extensions), extensions, second, path.join(second, "hooks")]) {
    fs.chmodSync(dir, 0o755);
  }
  assert.equal(launch("0.74.1"), "", "a copy alone is not an installation");
  const secondMarker = path.join(second, ".gemini-extension-install.json");
  fs.writeFileSync(secondMarker, "{}", { mode: 0o644 });
  for (const file of [path.join(second, "gemini-extension.json"), path.join(second, "hooks/hooks.json"), secondMarker]) {
    fs.chmodSync(file, 0o644);
  }
  assert.equal(launch("0.74.1"), "v2");
  const reporter = prepareGeminiExtension(control, { HOME: root });
  assert.equal(launch("0.74.0"), "v1");
  assert.equal(prepareGeminiExtension(control, { HOME: root }), reporter);
  fs.writeFileSync(reporter, 'process.stdout.write("reported")');
  const hooks = (folder) => JSON.parse(fs.readFileSync(path.join(folder, "hooks/hooks.json"))).hooks;
  const versions = [hooks(first), hooks(second)];
  assert.deepEqual(Object.keys(versions[1]), Object.keys(versions[0]));
  for (const event of ["SessionStart", "BeforeAgent", "AfterAgent"]) {
    const run = (env) => versions.map((version) => execFileSync("/bin/sh", ["-c", version[event][0].hooks[0].command],
      { env: { PATH: process.env.PATH, ...env }, encoding: "utf8" }));
    assert.deepEqual(run({ DURE_GEMINI_HOOK_V2_PATH: reporter }), ["{}", "reported"]);
    assert.deepEqual(run({ DURE_GEMINI_HOOK_PATH: reporter }), ["reported", "{}"]);
    assert.deepEqual(run({ DURE_GEMINI_HOOK_PATH: reporter, DURE_GEMINI_HOOK_V2_PATH: reporter }), ["reported", "{}"]);
  }
  assert.equal(launch("0.74.1"), "v2");
  assert(!fs.existsSync(first));
  fs.writeFileSync(path.join(second, "hooks/hooks.json"), "{}");
  assert.equal(launch("0.74.1"), "");
  assert.equal(fs.readFileSync(path.join(second, "hooks/hooks.json"), "utf8"), "{}");
});

test("Gemini events preserve the Host fence and separate approvals from completion", (t) => {
  const root = fixture(t);
  const transcript = path.join(root, "main.jsonl");
  fs.writeFileSync(transcript, JSON.stringify({ sessionId: conversation, kind: "main" }) + "\n");
  const mainEvent = (name, fields) => event(name, { transcript_path: transcript, ...fields });
  const normalize = (input) => normalizeGeminiReport(input, fence, root);
  for (const name of ["BeforeAgent", "BeforeModel", "BeforeTool", "AfterTool"]) {
    const request = normalizeGeminiReport(mainEvent(name), fence);
    assert.equal(request.report.activity, "working");
    assert.equal(request.report.working_ttl_ms, "86400000");
    assert.equal(request.expectedFence.terminal_epoch, fence.HMUX_TERMINAL_EPOCH);
  }
  const blocked = normalizeGeminiReport(mainEvent("Notification", { notification_type: "ToolPermission" }), fence);
  assert.equal(blocked.report.activity, "waiting");
  assert.equal(blocked.report.attention, "approval_required");
  assert.equal(blocked.report.turn_completed, false);
  const completed = mainEvent("AfterAgent", { prompt_response: "Done" });
  assert.equal(normalize(completed).report.turn_completed, false, "text alone cannot prove completion");
  normalize(mainEvent("BeforeModel"));
  normalize(mainEvent("AfterModel", { llm_response: { candidates: [{ finishReason: "STOP" }] } }));
  const first = normalize(completed);
  assert.equal(first.report.turn_completed, true);
  assert.equal(first.report.turn_completion_id, normalize(completed).report.turn_completion_id);
  assert.equal(first.report.turn_completion_id,
    normalize({ ...completed, timestamp: "2026-09-14T10:01:00.000Z" }).report.turn_completion_id);
  assert.equal(normalizeGeminiReport(mainEvent("AfterAgent", { prompt_response: "[no response text]" }), fence).report.turn_completed, false);
});

test("partial cancellation, errors, old chunks and tool work cannot reuse a completed model", (t) => {
  const root = fixture(t);
  const transcript = path.join(root, "main.jsonl");
  fs.writeFileSync(transcript, JSON.stringify({ sessionId: conversation, kind: "main" }) + "\n");
  const normalize = (seconds, name, fields = {}, environment = fence) => normalizeGeminiReport(event(name, {
    transcript_path: transcript, timestamp: `2026-09-14T10:00:${String(seconds).padStart(2, "0")}.000Z`, ...fields,
  }), environment, root);
  const stopped = { llm_response: { candidates: [{ finishReason: "STOP" }] } };
  normalize(1, "BeforeModel");
  normalize(2, "AfterModel", { llm_response: { candidates: [{ content: { parts: ["Partial"] } }] } });
  assert.equal(normalize(3, "AfterAgent", { prompt_response: "Partial" }).report.turn_completed, false);
  normalize(4, "BeforeModel"); normalize(5, "AfterModel", stopped);
  const completed = normalize(6, "AfterAgent", { prompt_response: "Done" });
  assert.equal(completed.report.turn_completed, true);
  normalize(7, "BeforeModel");
  assert.equal(normalize(5, "AfterModel", stopped), undefined, "old model completion must be ignored");
  assert.equal(normalize(8, "AfterAgent", { prompt_response: "Partial" }).report.turn_completed, false);
  normalize(9, "BeforeModel"); normalize(10, "AfterModel", stopped); normalize(11, "BeforeTool");
  assert.equal(normalize(12, "AfterAgent", { prompt_response: "Tool cancelled" }).report.turn_completed, false);
  normalize(13, "BeforeModel"); normalize(14, "AfterModel", stopped);
  assert.equal(normalize(15, "AfterAgent", { prompt_response: "Done" },
    { ...fence, HMUX_TERMINAL_EPOCH: "another-terminal" }).report.turn_completed, false);
  const next = normalize(15, "AfterAgent", { prompt_response: "Done" });
  assert.equal(next.report.turn_completed, true);
  assert.notEqual(next.report.turn_completion_id, completed.report.turn_completion_id);
  normalize(16, "SessionEnd");
  assert.equal(normalize(17, "AfterAgent", { prompt_response: "Late" }).report.turn_completed, false);
});

test("unknown events and incomplete identity cannot report Host state", () => {
  for (const key of Object.keys(fence)) {
    const incomplete = { ...fence }; delete incomplete[key];
    assert.equal(normalizeGeminiReport(event("BeforeAgent"), incomplete), undefined);
  }
  for (const input of [event("Unrecognized"), event("Notification", { notification_type: "Info" }),
    event("BeforeAgent", { session_id: "" }), event("BeforeAgent", { timestamp: "invalid" })]) {
    assert.equal(normalizeGeminiReport(input, fence), undefined);
  }
});

test("only a persisted matching main conversation can report activity or exact resume", (t) => {
  const root = fixture(t);
  const transcript = path.join(root, "session.jsonl");
  const input = event("SessionStart", { transcript_path: transcript });
  assert.equal(normalizeGeminiReport(input, fence), undefined);
  for (const header of [{ sessionId: "wrong", kind: "main" }, { sessionId: conversation, kind: "subagent" }]) {
    fs.writeFileSync(transcript, JSON.stringify(header) + "\n");
    assert.equal(normalizeGeminiReport(input, fence), undefined);
  }
  fs.writeFileSync(transcript, JSON.stringify({ sessionId: conversation, kind: "main" }) + "\n");
  assert.deepEqual(normalizeGeminiReport(input, fence).report.conversation_identity,
    { provider_id: "gemini", conversation_id: conversation });
});

function resumed(t) {
  const root = fixture(t);
  const older = path.join(root, "session-2026-09-14T09-59-905bbb07.jsonl");
  const current = path.join(root, "session-2026-09-14T10-00-905bbb07.jsonl");
  const header = JSON.stringify({ sessionId: conversation, kind: "main" }) + "\n";
  fs.writeFileSync(older, header);
  const normalize = (name, fields = {}) => normalizeGeminiReport(event(name, {
    transcript_path: current, ...fields,
  }), fence, root);
  return { root, older, current, header, normalize };
}

test("resume uses the persisted main sibling before the new transcript exists", (t) => {
  const { normalize } = resumed(t);
  assert.equal(normalize("BeforeAgent")?.report.activity, "working");
});

test("a headerless first model call on resume qualifies the original transcript's answer", (t) => {
  const { current, older, normalize } = resumed(t);
  fs.writeFileSync(current, JSON.stringify({ type: "user", content: [{ text: "Continue" }] }) + "\n");
  assert.equal(normalize("BeforeModel")?.report.activity, "working");
  normalize("AfterModel", { transcript_path: older, llm_response: { candidates: [{ finishReason: "STOP" }] } });
  const end = normalize("AfterAgent", { transcript_path: older, prompt_response: "Done" });
  assert.equal(end.report.turn_completed, true);
});

test("a long first message in the headerless transcript is not taken for a header", (t) => {
  const { current, normalize } = resumed(t);
  fs.writeFileSync(current, JSON.stringify({ type: "user", content: [{ text: "한".repeat(3000) }] }) + "\n");
  assert.equal(normalize("BeforeModel")?.report.activity, "working");
});

test("an explicit foreign or subagent header always wins over a main sibling", (t) => {
  const { current, older, normalize } = resumed(t);
  for (const header of [{ sessionId: conversation, kind: "subagent" },
    { sessionId: conversation.slice(0, -1) + "0", kind: "main" }]) {
    fs.writeFileSync(current, JSON.stringify(header) + "\n");
    assert.equal(normalize("BeforeModel"), undefined);
    fs.renameSync(current, older);
    assert.equal(normalize("BeforeModel"), undefined);
  }
});

test("a missing or headerless subagent transcript cannot borrow the parent identity", (t) => {
  const { root, older, header, normalize } = resumed(t);
  const nested = path.join(root, conversation);
  fs.mkdirSync(nested);
  fs.writeFileSync(path.join(nested, path.basename(older)), header);
  const child = "871e319a-2a24-4a7e-b111-267289e5a1af";
  const transcript_path = path.join(nested, child + ".jsonl");
  for (const record of [undefined, { type: "user" }, { sessionId: child, kind: "subagent" }]) {
    if (record) fs.writeFileSync(transcript_path, JSON.stringify(record) + "\n");
    assert.equal(normalize("BeforeModel", { transcript_path }), undefined);
  }
});

test("a resumed turn cannot use a symlink, directory or unrelated file as its sibling", (t) => {
  const { current, older, root, normalize } = resumed(t);
  const other = path.join(root, "session-2026-09-14T09-59-aaaaaaaa.jsonl");
  fs.renameSync(older, other);
  assert.equal(normalize("BeforeAgent"), undefined);
  fs.symlinkSync(other, older);
  assert.equal(normalize("BeforeAgent"), undefined);
  fs.unlinkSync(older);
  fs.mkdirSync(older);
  assert.equal(normalize("BeforeAgent"), undefined);
  fs.symlinkSync(other, current);
  assert.equal(normalize("BeforeAgent"), undefined);
});

test("resume bounds the directory walk even when no matching sibling is found", (t) => {
  const { normalize } = resumed(t);
  let reads = 0;
  let closed = false;
  t.mock.method(fs, "opendirSync", () => ({
    readSync() {
      reads++;
      return reads > 1024 ? null : { name: "unrelated" };
    },
    closeSync() { closed = true; },
  }));
  assert.equal(normalize("BeforeAgent"), undefined);
  assert.equal(reads, 1024);
  assert(closed);
});

test("a local agent's model calls carry the parent path but cannot finish its turn", (t) => {
  const { older, normalize } = resumed(t);
  const hook = (name, fields) => normalize(name, { transcript_path: older, ...fields });
  const stop = { llm_response: { candidates: [{ finishReason: "STOP" }] } };
  const tool = { tool_name: "invoke_agent", tool_input: { agent_name: "generalist", prompt: "Respond OK." } };
  hook("BeforeModel");
  hook("AfterModel", stop);
  hook("BeforeTool", tool);
  assert.equal(hook("BeforeModel").report.activity, "working");
  assert.equal(hook("Notification", { notification_type: "ToolPermission" }).report.attention, "approval_required",
    "its question still reaches the person");
  hook("AfterModel", stop);
  hook("AfterTool", tool);
  assert.equal(hook("AfterAgent", { prompt_response: "Interrupted" }).report.turn_completed, false);
  assert.equal(hook("BeforeModel").report.activity, "working");
  hook("AfterModel", stop);
  assert.equal(hook("AfterAgent", { prompt_response: "Done" }).report.turn_completed, true);
});


test("published entrypoints execute through a symlinked parent directory", (t) => {
  const root = fixture(t);
  const control = path.join(root, "control"); fs.mkdirSync(control, { mode: 0o700 });
  const alias = path.join(root, "alias"); fs.symlinkSync(control, alias);
  for (const file of ["managed-gemini-extension.mjs", "managed-gemini-hook.mjs", "managed-hook-extension.mjs", "managed-hook-report.mjs"]) {
    fs.copyFileSync(new URL(`../../crates/dure-app/resources/${file}`, import.meta.url), path.join(control, file));
  }
  const environment = { ...process.env, HOME: root, GEMINI_CLI_HOME: root };
  const selected = execFileSync(process.execPath, [path.join(alias, "managed-gemini-extension.mjs")],
    { env: environment, encoding: "utf8" });
  assert.equal(fs.realpathSync(selected), fs.realpathSync(path.join(control, "managed-gemini-hook.mjs")));
  assert.equal(execFileSync(process.execPath, [path.join(alias, "managed-gemini-hook.mjs")],
    { env: environment, input: "{}", encoding: "utf8" }), "{}");
});
