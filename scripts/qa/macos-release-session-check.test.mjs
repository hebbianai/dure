import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, test } from "vitest";
import {
	classifySessionPollTimeout,
	countBackendStarterFallbacks,
	countStarterFallbackLines,
	evaluateUpdateSessionCheck,
	findSessionRow,
	formatSessionCheckFailureLine,
	parseJsonOutput,
} from "./lib/macos-release-session-eval.mjs";

const scriptPath = fileURLToPath(new URL("./macos-release-session-check.mjs", import.meta.url));
const APP_UUID = "453C9392-521C-3C46-872B-9239EC538656";

function passingInput() {
	return {
		before: {
			agentId: "agent-before",
			sessionId: "sess-before",
			workspaceId: "ws-1",
			hostPid: 1001,
			hostInstanceId: "host-inst-before",
			previousVersion: "0.3.178",
			fallbacks: {
				hmuxStarterFallbackCount: 0,
				backendRanWithoutStarterCount: 0,
			},
		},
		afterTerminal: {
			agentId: "agent-term",
			sessionId: "sess-term",
			workspaceId: "ws-1",
		},
		afterChat: {
			agentId: "agent-chat",
			sessionId: null,
			workspaceId: null,
		},
		sessions: [
			{
				session_id: "sess-before",
				workspace_id: "ws-1",
				health: "healthy",
				host_instance_id: "host-inst-before",
				host_process: { process_id: 1001 },
				hostLaunchMode: "launchd_starter",
			},
			{
				session_id: "sess-term",
				workspace_id: "ws-1",
				health: "healthy",
				host_instance_id: "host-inst-term",
				host_process: { process_id: 2002 },
				hostLaunchMode: "launchd_starter",
			},
			{
				session_id: "sess-chat",
				workspace_id: "ws-chat",
				health: "healthy",
				host_instance_id: "host-inst-chat",
				host_process: { process_id: 3003 },
				hostLaunchMode: "launchd_starter",
				chatRuntime: { agentId: "agent-chat", name: "after-chat" },
			},
		],
		diagnostics: {
			runtimeIdentity: {
				backend: { processId: 900, launchMode: "launchd_starter" },
				sessions: [
					{ processId: 1001, launchMode: "launchd_starter" },
					{ processId: 2002, launchMode: "launchd_starter" },
					{ processId: 3003, launchMode: "launchd_starter" },
				],
			},
		},
		localNetworkStatus: {
			schemaVersion: 1,
			underStarter: true,
			starterBuild: APP_UUID,
		},
		appUsesSharedLibrary: true,
		appUuid: APP_UUID,
		starterFallbacks: { count: 0, files: [], sample: [] },
		backendFallbacks: { count: 0, files: [], sample: [] },
		isProcessAlive: (pid) => pid === 1001,
	};
}

describe("parseJsonOutput", () => {
	test("parses clean JSON and JSON preceded by log lines", () => {
		expect(parseJsonOutput('{"ok":true}\n')).toEqual({ ok: true });
		expect(parseJsonOutput('warning: something\n{"summary":{"state":"succeeded"}}\n')).toEqual({
			summary: { state: "succeeded" },
		});
		expect(parseJsonOutput("not json")).toBeNull();
	});
});

describe("findSessionRow", () => {
	test("matches terminal by session_id/workspace_id and Chat by chatRuntime.agentId", () => {
		const { sessions } = passingInput();
		expect(
			findSessionRow(sessions, { sessionId: "sess-term", workspaceId: "ws-1" })?.host_process
				?.process_id,
		).toBe(2002);
		expect(findSessionRow(sessions, { agentId: "agent-chat" })?.session_id).toBe("sess-chat");
		expect(findSessionRow(sessions, { sessionId: "missing" })).toBeNull();
	});
});

describe("evaluateUpdateSessionCheck", () => {
	test("passes when pre-update agent survives and backend + new terminal + new Chat run via launchd_starter with 0 new fallbacks", () => {
		const result = evaluateUpdateSessionCheck(passingInput());
		expect(result.ok).toBe(true);
		expect(result.failures).toEqual([]);
		expect(result.summary.beforeAgent.survivedPid).toBe(1001);
		expect(result.summary.beforeAgent.survivedHostInstanceId).toBe("host-inst-before");
		expect(result.summary.afterTerminal.hostLaunchMode).toBe("launchd_starter");
		expect(result.summary.afterChat.hostLaunchMode).toBe("launchd_starter");
		expect(result.summary.fallbacks).toMatchObject({
			hmuxStarterFallbackCount: 0,
			backendRanWithoutStarterCount: 0,
		});
	});

	test("fails if the pre-update agent changed Host PID, changed host_instance_id, or exited", () => {
		const input = passingInput();
		input.sessions[0].host_process.process_id = 1099;
		input.sessions[0].host_instance_id = "host-inst-restarted";
		input.isProcessAlive = () => false;
		const result = evaluateUpdateSessionCheck(input);
		expect(result.ok).toBe(false);
		expect(result.categories).toEqual(["old-agent-lost"]);
		expect(result.failureLine).toMatch(/^session check failed \[old-agent-lost\]: /);
		expect(result.failures.join("\n")).toContain("Host PID changed from 1001 to 1099");
		expect(result.failures.join("\n")).toContain("host_instance_id changed");
		expect(result.failures.join("\n")).toContain("no longer alive");
	});

	test("fails if new terminal or new Chat falls back to direct launch or misses hostLaunchMode", () => {
		const input = passingInput();
		delete input.sessions[1].hostLaunchMode;
		input.sessions[2].hostLaunchMode = "direct";
		input.diagnostics.runtimeIdentity.sessions[2].launchMode = "direct";
		const result = evaluateUpdateSessionCheck(input);
		expect(result.ok).toBe(false);
		expect(result.categories).toEqual(["without-starter"]);
		expect(result.failureLine).toMatch(/^session check failed \[without-starter\]: /);
		expect(result.failures.join("\n")).toContain("new terminal hostLaunchMode is missing");
		expect(result.failures.join("\n")).toContain("new Chat hostLaunchMode is direct");
		expect(result.failures.join("\n")).toContain("new Chat Host PID 3003 diagnostics launchMode is direct");
	});

	test("formats combined and single-line failure categories clearly", () => {
		const both = passingInput();
		both.isProcessAlive = () => false;
		both.diagnostics.runtimeIdentity.backend.launchMode = "direct";
		const result = evaluateUpdateSessionCheck(both);
		expect(result.categories).toEqual(["old-agent-lost", "without-starter"]);
		expect(result.failureLine).toMatch(/^session check failed \[old-agent-lost, without-starter\]: /);
		expect(result.failureLine).not.toContain("\n");
		expect(formatSessionCheckFailureLine(["test-setup"], "line1\nline2")).toBe(
			"session check failed [test-setup]: line1 line2",
		);
	});

	test("classifies a living but missing or unhealthy pre-update agent as old-agent-lost during session polling", () => {
		const missingOld = passingInput();
		missingOld.sessions = missingOld.sessions.slice(1);
		expect(
			classifySessionPollTimeout({
				...missingOld,
				isProcessAlive: () => true,
			}),
		).toEqual({ categories: ["old-agent-lost"], onlyBeforeUnhealthy: true });
		const missingEval = evaluateUpdateSessionCheck({ ...missingOld, isProcessAlive: () => true });
		expect(missingEval.ok).toBe(false);
		expect(missingEval.categories).toEqual(["old-agent-lost"]);
		expect(missingEval.failureLine).toMatch(/^session check failed \[old-agent-lost\]: /);

		const degradedOld = passingInput();
		degradedOld.sessions[0].health = "degraded";
		expect(
			classifySessionPollTimeout({
				...degradedOld,
				isProcessAlive: () => true,
			}),
		).toEqual({ categories: ["old-agent-lost"], onlyBeforeUnhealthy: true });

		const missingNew = passingInput();
		missingNew.sessions = missingNew.sessions.slice(0, 2);
		expect(
			classifySessionPollTimeout({
				...missingNew,
				isProcessAlive: () => true,
			}),
		).toEqual({ categories: ["test-setup"], onlyBeforeUnhealthy: false });
	});

	test("when previous_tag could not start an agent, skips only survival while keeping starter and fallback checks strict", () => {
		const skippedBefore = {
			skipped: true,
			skipReason: "previous release failed to start agent",
			previousVersion: "0.3.179",
			fallbacks: { hmuxStarterFallbackCount: 0, backendRanWithoutStarterCount: 0 },
		};
		const skippedPass = passingInput();
		skippedPass.before = skippedBefore;
		skippedPass.sessions = skippedPass.sessions.slice(1);
		const passed = evaluateUpdateSessionCheck(skippedPass);
		expect(passed.ok).toBe(true);
		expect(passed.summary.beforeAgent.skipped).toBe(true);

		const skippedFail = passingInput();
		skippedFail.before = skippedBefore;
		skippedFail.sessions = skippedFail.sessions.slice(1);
		skippedFail.sessions[1].hostLaunchMode = "direct";
		const failed = evaluateUpdateSessionCheck(skippedFail);
		expect(failed.ok).toBe(false);
		expect(failed.categories).toEqual(["without-starter"]);
	});

	test("fails if backend is not under starter, shared-executable UUID mismatches, or macos_local_network.v1 is missing on shared layout", () => {
		const input = passingInput();
		input.diagnostics.runtimeIdentity.backend.launchMode = "direct";
		input.localNetworkStatus = {
			schemaVersion: 1,
			underStarter: true,
			starterBuild: "11111111-2222-3333-4444-555555555555",
		};
		const mismatch = evaluateUpdateSessionCheck(input);
		expect(mismatch.ok).toBe(false);
		expect(mismatch.failures.join("\n")).toContain("diagnostics backend launchMode is direct");
		expect(mismatch.failures.join("\n")).toContain("does not match Dure.app UUID");

		const missingCap = passingInput();
		missingCap.localNetworkStatus = null;
		const capResult = evaluateUpdateSessionCheck(missingCap);
		expect(capResult.ok).toBe(false);
		expect(capResult.failures.join("\n")).toContain("macos_local_network.v1 capability/status is missing");
	});

	test("excludes pre-update fallback baseline and fails on any new post-update fallback", () => {
		const unchanged = passingInput();
		unchanged.before.fallbacks = { hmuxStarterFallbackCount: 1, backendRanWithoutStarterCount: 2 };
		unchanged.starterFallbacks = { count: 1, files: ["starter-fallback.jsonl"], sample: ["{}"] };
		unchanged.backendFallbacks = { count: 2, files: ["backend.log"], sample: ["{}"] };
		expect(evaluateUpdateSessionCheck(unchanged).ok).toBe(true);

		const regressed = passingInput();
		regressed.before.fallbacks = { hmuxStarterFallbackCount: 1, backendRanWithoutStarterCount: 1 };
		regressed.starterFallbacks = { count: 2, files: ["starter-fallback.jsonl"], sample: ["{}"] };
		regressed.backendFallbacks = { count: 3, files: ["backend.log"], sample: ["{}"] };
		const result = evaluateUpdateSessionCheck(regressed);
		expect(result.ok).toBe(false);
		expect(result.failures.join("\n")).toContain("expected 0 new Hmux starter fallbacks after update, found 1");
		expect(result.failures.join("\n")).toContain("expected 0 new backend ran_without_starter events after update, found 2");
	});
});

describe("fallback log readers and prepare phase", () => {
	const tempDirs = [];
	afterEach(() => {
		for (const dir of tempDirs.splice(0)) {
			fs.rmSync(dir, { recursive: true, force: true });
		}
	});

	function mkTemp() {
		const dir = fs.mkdtempSync(path.join(os.tmpdir(), "dure-release-session-check-"));
		tempDirs.push(dir);
		return dir;
	}

	test("counts Hmux starter-fallback.jsonl and rotated files", () => {
		const discovery = mkTemp();
		expect(countStarterFallbackLines(discovery).count).toBe(0);
		const dir = path.join(discovery, ".diagnostics", "runtime-v1");
		fs.mkdirSync(dir, { recursive: true });
		fs.writeFileSync(path.join(dir, "starter-fallback.jsonl"), '{"event":"macos_starter_fallback"}\n\n');
		fs.writeFileSync(path.join(dir, "starter-fallback.jsonl.1"), '{"event":"macos_starter_fallback"}\n{"event":"macos_starter_fallback"}\n');
		fs.writeFileSync(path.join(dir, "runtime.jsonl"), '{"event":"host_ready"}\n');
		const result = countStarterFallbackLines(discovery);
		expect(result.count).toBe(3);
		expect(result.files).toEqual(["starter-fallback.jsonl", "starter-fallback.jsonl.1"]);
	});

	test("counts backend ran_without_starter lines across backend.log and rotated files", () => {
		const dureHome = mkTemp();
		expect(countBackendStarterFallbacks(dureHome).count).toBe(0);
		const dir = path.join(dureHome, "backend", "logs");
		fs.mkdirSync(dir, { recursive: true });
		fs.writeFileSync(
			path.join(dir, "backend.log"),
			'{"event":"started"}\n{"event":"ran_without_starter","step":"launch"}\n',
		);
		fs.writeFileSync(
			path.join(dir, "backend.log.1"),
			'{"event":"ran_without_starter","step":"socket"}\n',
		);
		const result = countBackendStarterFallbacks(dureHome);
		expect(result.count).toBe(2);
		expect(result.files).toEqual(["backend.log", "backend.log.1"]);
	});

	test("--phase prepare sets up fake terminal Claude, shell profiles, disposable git repo, and trust file", () => {
		const root = mkTemp();
		const run = spawnSync(process.execPath, [scriptPath, "--phase", "prepare", "--root", root], {
			encoding: "utf8",
		});
		expect(run.status, run.stderr).toBe(0);
		const fakeClaude = path.join(root, "fakebin", "claude");
		expect(fs.existsSync(fakeClaude)).toBe(true);
		const version = spawnSync(fakeClaude, ["--version"], { encoding: "utf8" });
		expect(version.status).toBe(0);
		expect(version.stdout.trim()).toBe("claude-code 0.0.0-dure-qa");
		for (const profile of [".zprofile", ".profile", ".bash_profile"]) {
			const content = fs.readFileSync(path.join(root, "home", profile), "utf8");
			expect(content).toContain(path.join(fs.realpathSync(root), "fakebin"));
		}
		const claudeJson = JSON.parse(fs.readFileSync(path.join(root, "home", ".claude.json"), "utf8"));
		expect(claudeJson.projects[fs.realpathSync(path.join(root, "project"))]).toEqual({
			hasTrustDialogAccepted: true,
		});
	});

	test("CLI setup errors end stderr with a single classified [test-setup] line", () => {
		const run = spawnSync(
			process.execPath,
			[scriptPath, "--phase", "before", "--root", path.join(mkTemp(), "nonexistent")],
			{ encoding: "utf8" },
		);
		expect(run.status).toBe(1);
		const lastLine = run.stderr.trim().split(/\r?\n/u).at(-1);
		expect(lastLine).toMatch(/^session check failed \[test-setup\]: /);
	});
});
