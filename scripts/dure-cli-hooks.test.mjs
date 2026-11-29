// dure hooks — removing the retired checkpoint SessionStart hook.
// Invariants: (1) removal is additive-safe — other tools' hooks (bd prime and
// the like) are never touched, (2) only providers that are present are
// visited, (3) it is idempotent, (4) a broken settings file fails without
// being modified, (5) `checkpoint --hook-json`, which old registrations still
// call, stays a silent `{}` no-op everywhere.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";

const CLI = path.resolve(
	path.dirname(fileURLToPath(import.meta.url)),
	"../cli/dure.mjs",
);
const RETIRED_HOOK = {
	type: "command",
	command: "dure checkpoint --hook-json",
};
const temporaryDirectories = [];
afterEach(() => {
	for (const directory of temporaryDirectories.splice(0)) {
		fs.rmSync(directory, { recursive: true, force: true });
	}
});

function run(cwd, args, env = {}) {
	return spawnSync(process.execPath, [CLI, ...args], {
		cwd,
		encoding: "utf8",
		env: {
			...process.env,
			HOME: cwd,
			DURE_HOME: path.join(cwd, "app-home"),
			DURE_APP_CHANNEL: "stable",
			DURE_INVOKED_AS: "dure",
			HEBBIAN_AGENT: "",
			HEBBIAN_SESSION: "",
			HMUX_SESSION_ID: "",
			...env,
		},
	});
}

function temporaryRoot() {
	const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-hooks-"));
	temporaryDirectories.push(root);
	return root;
}

function writeRegistry(root, value) {
	const appRoot = path.join(root, "app-home");
	fs.mkdirSync(appRoot, { recursive: true });
	fs.writeFileSync(
		path.join(appRoot, "agents.json"),
		typeof value === "string" ? value : JSON.stringify(value),
	);
}

function writeJson(root, directory, file, value) {
	fs.mkdirSync(path.join(root, directory), { recursive: true });
	fs.writeFileSync(
		path.join(root, directory, file),
		typeof value === "string" ? value : JSON.stringify(value),
	);
}

function readJson(root, directory, file) {
	return JSON.parse(fs.readFileSync(path.join(root, directory, file), "utf8"));
}

describe("dure hooks", () => {
	it("removes the retired Gemini hook and keeps the rest of settings.json", () => {
		const root = temporaryRoot();
		// Gemini's settings.json is not hook-only: theme and other tools' hooks live there.
		writeJson(root, ".gemini", "settings.json", {
			theme: "Default",
			hooks: {
				BeforeAgent: [{ hooks: [{ type: "command", command: "orca-hook" }] }],
				SessionStart: [{ hooks: [RETIRED_HOOK] }],
			},
		});
		expect(run(root, ["hooks", "uninstall"]).status).toBe(0);
		const removed = readJson(root, ".gemini", "settings.json");
		expect(removed.theme).toBe("Default");
		expect(removed.hooks.SessionStart).toBeUndefined();
		expect(removed.hooks.BeforeAgent).toHaveLength(1);
	});

	it("skips providers whose settings directory is absent and creates nothing", () => {
		const root = temporaryRoot();
		const result = run(root, ["hooks", "uninstall"]);
		expect(result.status).toBe(0);
		expect(result.stdout).toContain("Not registered (Claude Code)");
		expect(result.stdout).not.toContain("Codex");
		expect(result.stdout).not.toContain("Gemini");
		expect(fs.existsSync(path.join(root, ".claude"))).toBe(false);
		expect(fs.existsSync(path.join(root, ".codex"))).toBe(false);
		expect(fs.existsSync(path.join(root, ".gemini"))).toBe(false);
	});

	it("removes the retired Codex and Claude hooks and keeps other tools' hooks", () => {
		const root = temporaryRoot();
		writeJson(root, ".codex", "hooks.json", {
			hooks: {
				Stop: [{ hooks: [{ type: "command", command: "other-tool stop" }] }],
				SessionStart: [{ matcher: "startup|resume|clear", hooks: [RETIRED_HOOK] }],
			},
		});
		writeJson(root, ".claude", "settings.json", {
			hooks: { SessionStart: [{ matcher: "", hooks: [RETIRED_HOOK] }] },
		});
		expect(run(root, ["hooks", "uninstall"]).status).toBe(0);
		const codex = readJson(root, ".codex", "hooks.json");
		expect(codex.hooks.SessionStart).toBeUndefined();
		expect(codex.hooks.Stop).toHaveLength(1);
		expect(readJson(root, ".claude", "settings.json")).toEqual({});
	});

	it("removes only the retired entry, keeps other hooks and is idempotent", () => {
		const root = temporaryRoot();
		writeJson(root, ".claude", "settings.json", {
			hooks: {
				SessionStart: [
					{ matcher: "", hooks: [{ type: "command", command: "bd prime --hook-json" }] },
					{ matcher: "", hooks: [RETIRED_HOOK] },
				],
			},
			enabledPlugins: { x: true },
		});
		expect(run(root, ["hooks", "uninstall"]).status).toBe(0);
		const removed = readJson(root, ".claude", "settings.json");
		expect(removed.hooks.SessionStart).toHaveLength(1);
		expect(removed.hooks.SessionStart[0].hooks[0].command).toContain("bd prime");
		expect(removed.enabledPlugins).toEqual({ x: true });
		const again = run(root, ["hooks", "uninstall"]);
		expect(again.status).toBe(0);
		expect(again.stdout).toContain("Not registered (Claude Code)");
		expect(readJson(root, ".claude", "settings.json")).toEqual(removed);
	});

	it("leaves a broken settings.json untouched and fails", () => {
		const root = temporaryRoot();
		writeJson(root, ".claude", "settings.json", "{broken");
		const result = run(root, ["hooks", "uninstall"]);
		expect(result.status).not.toBe(0);
		expect(
			fs.readFileSync(path.join(root, ".claude", "settings.json"), "utf8"),
		).toBe("{broken");
	});

	it.each([
		["install", ["install"]],
		["status", ["status"]],
		["without a subcommand", []],
	])(
		"no longer installs or reports hooks: dure hooks %s prints usage only",
		(_label, sub) => {
			const root = temporaryRoot();
			const result = run(root, ["hooks", ...sub]);
			expect(result.status).toBe(0);
			expect(result.stdout).toBe(
				"dure hooks uninstall [--global]   Remove the checkpoint SessionStart hook older CLIs installed\n",
			);
			expect(fs.existsSync(path.join(root, ".claude"))).toBe(false);
		},
	);

	it("--hook-json is silent outside a Dure pane (global registration safety)", () => {
		const root = temporaryRoot();
		const result = run(root, ["checkpoint", "--hook-json"]);
		expect(result.status).toBe(0);
		// No-op JSON: Gemini requires hook stdout to be valid JSON (empty output warns).
		expect(result.stdout).toBe("{}\n");
		expect(result.stderr).toBe("");
	});

	it.each([
		["a missing registry", undefined],
		["a broken registry", "{broken"],
		["a registry without the current session", { agents: [] }],
		["a registry with a broken entry", { agents: [null] }],
	])("--hook-json stays silent with %s", (_label, registry) => {
		const root = temporaryRoot();
		if (registry !== undefined) writeRegistry(root, registry);
		const result = run(root, ["checkpoint", "--hook-json"], {
			HMUX_SESSION_ID: "session-1",
		});
		expect(result.status).toBe(0);
		expect(result.stdout).toBe("{}\n");
		expect(result.stderr).toBe("");
	});

	it.each([
		["an invalid app channel", { DURE_APP_CHANNEL: "../escape" }],
		["a deprecated invocation name", { DURE_INVOKED_AS: "hebbian-ide" }],
	])("--hook-json does not leak %s", (_label, env) => {
		const root = temporaryRoot();
		const result = run(root, ["checkpoint", "--hook-json"], env);
		expect(result.status).toBe(0);
		expect(result.stdout).toBe("{}\n");
		expect(result.stderr).toBe("");
	});

	it("does not treat a --hook-json the parser consumed as the fail-open hook", () => {
		const root = temporaryRoot();
		const result = run(root, ["checkpoint", "--agent", "--hook-json"], {
			DURE_APP_CHANNEL: "../escape",
		});
		expect(result.status).not.toBe(0);
		expect(result.stderr).toContain("DURE_APP_CHANNEL");
	});

	it("does not replace an empty canonical channel with the legacy value", () => {
		const root = temporaryRoot();
		const result = run(root, ["ls"], {
			DURE_APP_CHANNEL: "",
			HEBBIAN_APP_CHANNEL: "stable",
		});
		expect(result.status).not.toBe(0);
		expect(result.stderr).toContain("DURE_APP_CHANNEL");
	});

	it("--hook-json emits only no-op JSON inside a session too (checkpoint retired)", () => {
		// The checkpoint discipline retired 2026-08-27 — the line was never read
		// and agent self-narration duplicated the attention authority. Hooks
		// stay registered until uninstalled, so the command must keep emitting
		// valid no-op JSON (Gemini requires parseable stdout).
		const root = temporaryRoot();
		writeRegistry(root, {
			agents: [
				{
					name: "agent-1",
					displayName: "Hmux agent",
					sessionId: "session-1",
				},
			],
		});
		const result = run(root, ["checkpoint", "--hook-json"], {
			HMUX_SESSION_ID: "session-1",
		});
		expect(result.status).toBe(0);
		expect(result.stderr).toBe("");
		expect(JSON.parse(result.stdout)).toEqual({});
	});
});
