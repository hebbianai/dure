#!/usr/bin/env node
// Verifies macOS session-starter launches and agent survival across a packaged
// release update inside scripts/qa/macos-release-launch-check.sh (#4060):
//
//   --phase prepare  Prepares the disposable update root before the previous
//                    release starts: fake terminal Claude on PATH and in login
//                    shell profiles, a disposable Git repository, and Claude
//                    trust state so no real provider or account is ever used.
//   --phase before   Starts one terminal agent under the previous release's
//                    running backend and records its session and live Host PID.
//   --phase after    After Dure.app is swapped and the new release's backend is
//                    running:
//                      1. Verifies the agent started before the update is still
//                         healthy with the exact same live Host PID.
//                      2. Verifies the new backend runs under the verified
//                         session starter (and matches Dure.app's build UUID in
//                         the shared-executable layout).
//                      3. Installs the fake Claude Agent SDK runtime, starts
//                         one new terminal agent and one new Chat agent, and
//                         verifies both report hostLaunchMode=launchd_starter in
//                         sessions.list and launchMode=launchd_starter in
//                         `dure diagnostics --json`.
//                      4. Verifies 0 Hmux starter fallbacks and 0 backend
//                         `ran_without_starter` fallbacks.
//
// usage:
//   node scripts/qa/macos-release-session-check.mjs \
//     --phase prepare|before|after \
//     --root <update-roots-dir> \
//     [--app <Dure.app>] \
//     [--evidence <dir>]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath, pathToFileURL } from "node:url";
import { parseArgs } from "node:util";
import {
	APP_LIBRARY_RELATIVE_PATH,
	readBuildUuid,
	readBundleInfo,
} from "../lib/macos-session-starter.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, "../..");

const SESSIONS_LIST_MAX_ITEMS = 128;
const SESSIONS_LIST_PROBE_BUDGET_MS = 2_000;
const SESSION_POLL_TIMEOUT_MS = 30_000;
const SESSION_POLL_INTERVAL_MS = 1_000;
const COMMAND_TIMEOUT_MS = 180_000;
const BEFORE_RECORD_FILE = "before-session.json";
const PROJECT_ID = "qa";

/** Parses JSON from command output, tolerating any leading non-JSON lines. */
export function parseJsonOutput(text) {
	if (typeof text !== "string") return null;
	const trimmed = text.trim();
	if (!trimmed) return null;
	try {
		return JSON.parse(trimmed);
	} catch {
		const start = trimmed.search(/^\{/mu);
		if (start < 0) return null;
		try {
			return JSON.parse(trimmed.slice(start));
		} catch {
			return null;
		}
	}
}

function readLinesIfFile(filePath) {
	try {
		const stat = fs.lstatSync(filePath);
		if (!stat.isFile()) return [];
		return fs.readFileSync(filePath, "utf8").split(/\r?\n/u).filter((line) => line.trim().length > 0);
	} catch {
		return [];
	}
}

/** Counts Hmux macOS starter fallback records under `discoveryRoot`. */
export function countStarterFallbackLines(discoveryRoot) {
	const dir = path.join(discoveryRoot, ".diagnostics", "runtime-v1");
	if (!fs.existsSync(dir)) return { count: 0, files: [], sample: [] };
	const files = fs
		.readdirSync(dir)
		.filter((name) => name === "starter-fallback.jsonl" || /^starter-fallback\.jsonl\.\d+$/u.test(name))
		.sort();
	let count = 0;
	const sample = [];
	for (const name of files) {
		const lines = readLinesIfFile(path.join(dir, name));
		count += lines.length;
		for (const line of lines) {
			if (sample.length < 5) sample.push(line.slice(0, 400));
		}
	}
	return { count, files, sample };
}

/** Counts backend `ran_without_starter` events under `dureHome/backend/logs`. */
export function countBackendStarterFallbacks(dureHome) {
	const dir = path.join(dureHome, "backend", "logs");
	if (!fs.existsSync(dir)) return { count: 0, files: [], sample: [] };
	const files = fs
		.readdirSync(dir)
		.filter((name) => name === "backend.log" || name.startsWith("backend.log."))
		.sort();
	let count = 0;
	const sample = [];
	for (const name of files) {
		const lines = readLinesIfFile(path.join(dir, name));
		for (const line of lines) {
			let matched = false;
			try {
				matched = JSON.parse(line)?.event === "ran_without_starter";
			} catch {
				matched = /"event"\s*:\s*"ran_without_starter"/u.test(line);
			}
			if (matched) {
				count += 1;
				if (sample.length < 5) sample.push(line.slice(0, 400));
			}
		}
	}
	return { count, files, sample };
}

/** Finds a `sessions.list` row matching `target` (by sessionId/workspaceId or Chat/agent ID). */
export function findSessionRow(sessions, target) {
	if (!Array.isArray(sessions) || !target) return null;
	if (target.sessionId) {
		const bySession = sessions.find(
			(row) =>
				row?.session_id === target.sessionId &&
				(!target.workspaceId || row?.workspace_id === target.workspaceId),
		);
		if (bySession) return bySession;
	}
	if (target.agentId) {
		const byChat = sessions.find((row) => row?.chatRuntime?.agentId === target.agentId);
		if (byChat) return byChat;
		const byIdentity = sessions.find((row) => row?.agentIdentity?.agentId === target.agentId);
		if (byIdentity) return byIdentity;
	}
	return null;
}

function positivePid(value) {
	return Number.isSafeInteger(value) && value > 0 ? value : null;
}

function normalizeUuid(value) {
	return typeof value === "string" ? value.trim().toUpperCase() : null;
}

function defaultIsProcessAlive(pid) {
	try {
		process.kill(pid, 0);
		return true;
	} catch (error) {
		return error?.code === "EPERM";
	}
}

/** Pure evaluation of all post-update session-starter and survival checks. */
export function evaluateUpdateSessionCheck({
	before,
	afterTerminal,
	afterChat,
	sessions,
	diagnostics,
	localNetworkStatus,
	appUsesSharedLibrary,
	appUuid,
	starterFallbacks,
	backendFallbacks,
	isProcessAlive = defaultIsProcessAlive,
}) {
	const failures = [];
	const beforeRow = findSessionRow(sessions, before);
	const afterTerminalRow = findSessionRow(sessions, afterTerminal);
	const afterChatRow = findSessionRow(sessions, afterChat);

	// 1. Agent started before the update survives with the exact same live Host PID.
	const beforeCurrentPid = positivePid(beforeRow?.host_process?.process_id);
	const beforeAlive = before?.hostPid ? isProcessAlive(before.hostPid) : false;
	if (!beforeRow) {
		failures.push(`pre-update agent ${before?.sessionId ?? before?.agentId ?? "unknown"} is missing from sessions.list after update`);
	} else {
		if (beforeRow.health !== "healthy") {
			failures.push(`pre-update agent health is ${beforeRow.health}, expected healthy`);
		}
		if (beforeCurrentPid !== before.hostPid) {
			failures.push(`pre-update agent Host PID changed from ${before.hostPid} to ${beforeCurrentPid}`);
		}
	}
	if (!beforeAlive) {
		failures.push(`pre-update agent Host PID ${before?.hostPid} is no longer alive after update`);
	}

	// 2. Backend runs under the verified session starter (and matches shared-executable UUID).
	const backendLaunchMode = diagnostics?.runtimeIdentity?.backend?.launchMode ?? null;
	if (backendLaunchMode !== "launchd_starter") {
		failures.push(`diagnostics backend launchMode is ${backendLaunchMode ?? "missing"}, expected launchd_starter`);
	}
	const expectedUuid = normalizeUuid(appUuid);
	const observedStarterUuid = normalizeUuid(localNetworkStatus?.starterBuild);
	if (localNetworkStatus !== null) {
		if (localNetworkStatus?.underStarter !== true) {
			failures.push(`macos_local_network.status underStarter is ${String(localNetworkStatus?.underStarter)}, expected true`);
		}
		if (appUsesSharedLibrary) {
			if (!expectedUuid || observedStarterUuid !== expectedUuid) {
				failures.push(
					`macos_local_network.status starterBuild (${observedStarterUuid ?? "missing"}) does not match Dure.app UUID (${expectedUuid ?? "missing"})`,
				);
			}
		}
	}

	// 3. New terminal and Chat sessions both report hostLaunchMode=launchd_starter
	//    and appear in `dure diagnostics --json` as launchd_starter.
	const diagnosticSessions = Array.isArray(diagnostics?.runtimeIdentity?.sessions)
		? diagnostics.runtimeIdentity.sessions
		: [];
	const checkNewSession = (label, row, target) => {
		if (!row) {
			failures.push(`${label} (${target?.agentId ?? target?.sessionId ?? "unknown"}) is missing from sessions.list`);
			return { hostPid: null, hostLaunchMode: null, diagnosticsLaunchMode: null };
		}
		const hostPid = positivePid(row?.host_process?.process_id);
		const hostLaunchMode = row?.hostLaunchMode ?? null;
		if (row.health !== "healthy") {
			failures.push(`${label} health is ${row.health}, expected healthy`);
		}
		if (hostLaunchMode !== "launchd_starter") {
			failures.push(`${label} hostLaunchMode is ${hostLaunchMode ?? "missing"}, expected launchd_starter`);
		}
		if (!hostPid) {
			failures.push(`${label} has no positive host_process.process_id`);
			return { hostPid: null, hostLaunchMode, diagnosticsLaunchMode: null };
		}
		const diagEntry = diagnosticSessions.find((entry) => entry?.processId === hostPid);
		const diagnosticsLaunchMode = diagEntry?.launchMode ?? null;
		if (diagnosticsLaunchMode !== "launchd_starter") {
			failures.push(
				`${label} Host PID ${hostPid} diagnostics launchMode is ${diagnosticsLaunchMode ?? "missing"}, expected launchd_starter`,
			);
		}
		return { hostPid, hostLaunchMode, diagnosticsLaunchMode };
	};

	const terminalObserved = checkNewSession("new terminal", afterTerminalRow, afterTerminal);
	const chatObserved = checkNewSession("new Chat", afterChatRow, afterChat);
	if (
		terminalObserved.hostPid &&
		chatObserved.hostPid &&
		terminalObserved.hostPid === chatObserved.hostPid
	) {
		failures.push(`new terminal and new Chat unexpectedly share Host PID ${terminalObserved.hostPid}`);
	}

	// 4. Zero Hmux and backend starter fallbacks.
	const hmuxFallbacks = starterFallbacks?.count ?? 0;
	const backendFallbackCount = backendFallbacks?.count ?? 0;
	if (hmuxFallbacks !== 0) {
		failures.push(`expected 0 Hmux starter fallbacks, found ${hmuxFallbacks}`);
	}
	if (backendFallbackCount !== 0) {
		failures.push(`expected 0 backend ran_without_starter events, found ${backendFallbackCount}`);
	}

	return {
		ok: failures.length === 0,
		failures,
		summary: {
			beforeAgent: {
				agentId: before?.agentId ?? null,
				sessionId: before?.sessionId ?? null,
				previousVersion: before?.previousVersion ?? null,
				hostPid: before?.hostPid ?? null,
				survivedPid: beforeCurrentPid,
				alive: beforeAlive,
				health: beforeRow?.health ?? null,
				hostLaunchMode: beforeRow?.hostLaunchMode ?? null,
			},
			backend: {
				launchMode: backendLaunchMode,
				processId: diagnostics?.runtimeIdentity?.backend?.processId ?? null,
				underStarter: localNetworkStatus?.underStarter ?? null,
				starterBuild: observedStarterUuid,
				appUsesSharedLibrary: Boolean(appUsesSharedLibrary),
				appUuid: expectedUuid,
			},
			afterTerminal: {
				agentId: afterTerminal?.agentId ?? null,
				sessionId: afterTerminal?.sessionId ?? null,
				...terminalObserved,
			},
			afterChat: {
				agentId: afterChat?.agentId ?? null,
				sessionId: afterChatRow?.session_id ?? afterChat?.sessionId ?? null,
				...chatObserved,
			},
			fallbacks: {
				hmuxStarterFallbackCount: hmuxFallbacks,
				backendRanWithoutStarterCount: backendFallbackCount,
			},
		},
	};
}

function rootPaths(rootDir) {
	const root = fs.realpathSync(rootDir);
	const home = path.join(root, "home");
	const dureHome = path.join(root, "dure");
	const discovery = path.join(root, "discovery");
	const tmp = path.join(root, "tmp");
	const fakeBin = path.join(root, "fakebin");
	const project = path.join(root, "project");
	const capture = path.join(root, "capture");
	const cliInstall = path.join(home, ".local", "share", "hebbian-ide-cli");
	return {
		root,
		home,
		dureHome,
		discovery,
		tmp,
		fakeBin,
		project,
		capture,
		cliInstall,
		beforeRecord: path.join(root, BEFORE_RECORD_FILE),
	};
}

function installedCliPaths(paths) {
	const current = fs.realpathSync(path.join(paths.cliInstall, "current"));
	const bin = path.join(current, "bin");
	const node = path.join(bin, "node");
	const dureScript = path.join(bin, "dure.mjs");
	if (!fs.existsSync(node) || !fs.existsSync(dureScript)) {
		throw new Error(`installed Dure CLI is incomplete under ${bin}`);
	}
	return { current, bin, node, dureScript };
}

function isolatedEnv(paths, cliBin) {
	const env = { ...process.env };
	delete env.HMUX_SESSION_ID;
	delete env.HMUX_WORKSPACE_ID;
	delete env.DURE_AGENT_ID;
	delete env.DURE_APP_CHANNEL;
	const basePath = env.PATH || "/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";
	return {
		...env,
		HOME: paths.home,
		DURE_HOME: paths.dureHome,
		HMUX_DISCOVERY_ROOT: paths.discovery,
		TMPDIR: paths.tmp,
		DURE_QA_CAPTURE_DIR: paths.capture,
		PATH: [paths.fakeBin, ...(cliBin ? [cliBin] : []), basePath].join(":"),
	};
}

function runDure(paths, cli, args, { allowFailure = false } = {}) {
	const env = isolatedEnv(paths, cli.bin);
	const result = spawnSync(cli.node, [cli.dureScript, ...args], {
		env,
		cwd: paths.project,
		encoding: "utf8",
		timeout: COMMAND_TIMEOUT_MS,
		maxBuffer: 32 * 1024 * 1024,
	});
	const stdout = result.stdout ?? "";
	const stderr = result.stderr ?? "";
	const json = parseJsonOutput(stdout);
	if (!allowFailure && (result.error || result.status !== 0)) {
		const detail =
			result.error?.message ||
			json?.error?.message ||
			stderr.trim() ||
			stdout.trim() ||
			`exit ${result.status ?? result.signal}`;
		throw new Error(`dure ${args.join(" ")} failed: ${detail}`);
	}
	return { status: result.status, signal: result.signal, stdout, stderr, json };
}

async function runDurePastRecovering(paths, cli, args, attempts = 8) {
	let last;
	for (let attempt = 1; attempt <= attempts; attempt += 1) {
		last = runDure(paths, cli, args, { allowFailure: true });
		if (last.status === 0) return last;
		const recovering =
			last.stdout.includes('"recovering"') ||
			last.stderr.includes("recovering") ||
			last.json?.error?.code === "recovering";
		if (!recovering || attempt === attempts) {
			throw new Error(
				`dure ${args.join(" ")} failed (exit ${last.status ?? last.signal}): ${(last.stderr || last.stdout).trim().slice(0, 1000)}`,
			);
		}
		await delay(2_000);
	}
	return last;
}

async function loadLocalBackendClient(paths, cli) {
	const env = isolatedEnv(paths, cli.bin);
	const localBackendUrl = pathToFileURL(path.join(cli.bin, "lib", "local-backend.mjs")).href;
	const transportUrl = pathToFileURL(path.join(cli.bin, "lib", "backend-transport.mjs")).href;
	const { recordedManagedLocalProfile } = await import(localBackendUrl);
	const { performBackendProfileRequest } = await import(transportUrl);
	const profile = recordedManagedLocalProfile(env);
	if (!profile) {
		throw new Error("no recorded managed local backend profile after CLI reconciliation");
	}
	const request = async (operation, requiredCapabilities, body, deadlineMs = 30_000) => {
		const response = await performBackendProfileRequest(
			profile,
			{ operation, requiredCapabilities, body },
			{ deadlineMs, environment: env },
		);
		if (response?.kind !== "dure.backend.response") {
			throw new Error(
				`backend ${operation} returned ${response?.kind ?? "unknown"}: ${JSON.stringify(response?.error ?? response).slice(0, 500)}`,
			);
		}
		return response.result;
	};
	return { profile, request };
}

async function listBackendSessions(client) {
	const result = await client.request(
		"sessions.list",
		["sessions.list"],
		{
			schemaVersion: 1,
			probeBudgetMs: SESSIONS_LIST_PROBE_BUDGET_MS,
			maxItems: SESSIONS_LIST_MAX_ITEMS,
		},
		30_000,
	);
	if (!Array.isArray(result?.sessions)) {
		throw new Error(`unexpected sessions.list payload: ${JSON.stringify(result).slice(0, 500)}`);
	}
	return result.sessions;
}

async function waitForHealthySession(client, target, label) {
	const deadline = Date.now() + SESSION_POLL_TIMEOUT_MS;
	let lastRow = null;
	while (Date.now() < deadline) {
		const sessions = await listBackendSessions(client);
		const row = findSessionRow(sessions, target);
		if (row) {
			lastRow = row;
			if (row.health === "healthy" && positivePid(row?.host_process?.process_id)) {
				return { row, sessions };
			}
		}
		await delay(SESSION_POLL_INTERVAL_MS);
	}
	throw new Error(
		`${label} did not reach healthy session with host PID within ${SESSION_POLL_TIMEOUT_MS}ms (last=${JSON.stringify(lastRow)})`,
	);
}

async function installFakeClaudeChatRuntime(paths, cli) {
	const driverDir = path.join(cli.bin, "provider-drivers", "claude");
	const { loadPinnedClaudeSdkRuntime } = await import(
		pathToFileURL(path.join(driverDir, "sdk-runtime.mjs")).href
	);
	const { claudeRuntimeTarget, installClaudeRuntimeArtifact } = await import(
		pathToFileURL(path.join(driverDir, "claude-runtime-artifact.mjs")).href
	);
	const sdk = await loadPinnedClaudeSdkRuntime();
	const fakeFixture = path.join(
		repoRoot,
		"crates",
		"dure-app",
		"control-plane",
		"tests",
		"fixtures",
		"fake-claude-agent-sdk-cli.mjs",
	);
	if (!fs.existsSync(fakeFixture)) {
		throw new Error(`missing fake Claude Agent SDK fixture at ${fakeFixture}`);
	}
	const wrapper = path.join(paths.fakeBin, "fake-claude-sdk");
	const quote = (value) => `'${String(value).replaceAll("'", "'\\''")}'`;
	fs.writeFileSync(
		wrapper,
		[
			"#!/bin/sh",
			`export DURE_FAKE_CLAUDE_CODE_VERSION=${quote(sdk.metadata.claudeCodeVersion)}`,
			`exec ${quote(cli.node)} ${quote(fakeFixture)} "$@"`,
			"",
		].join("\n"),
		{ mode: 0o700 },
	);
	fs.chmodSync(wrapper, 0o700);
	const runtimesDir = path.join(paths.dureHome, "runtimes");
	const runtimeRoot = path.join(runtimesDir, "claude-code");
	fs.mkdirSync(runtimeRoot, { mode: 0o700, recursive: true });
	fs.chmodSync(runtimesDir, 0o700);
	fs.chmodSync(runtimeRoot, 0o700);
	await installClaudeRuntimeArtifact({
		claudeCodeVersion: sdk.metadata.claudeCodeVersion,
		runtimeRoot,
		sdkVersion: sdk.metadata.sdkVersion,
		sourceExecutable: wrapper,
		target: claudeRuntimeTarget(),
	});
	return {
		claudeCodeVersion: sdk.metadata.claudeCodeVersion,
		sdkVersion: sdk.metadata.sdkVersion,
	};
}

function phasePrepare(rootDir) {
	fs.mkdirSync(rootDir, { recursive: true, mode: 0o700 });
	const paths = rootPaths(rootDir);
	for (const dir of [
		paths.home,
		paths.dureHome,
		paths.discovery,
		paths.tmp,
		paths.fakeBin,
		paths.project,
		paths.capture,
	]) {
		fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
		fs.chmodSync(dir, 0o700);
	}
	const fakeClaudeSource = path.join(repoRoot, "scripts", "qa", "fake-provider", "claude");
	if (!fs.existsSync(fakeClaudeSource)) {
		throw new Error(`missing fake terminal Claude provider at ${fakeClaudeSource}`);
	}
	const quote = (value) => `'${String(value).replaceAll("'", "'\\''")}'`;
	const fakeClaudeBin = path.join(paths.fakeBin, "claude");
	fs.writeFileSync(
		fakeClaudeBin,
		[
			"#!/bin/bash",
			`export DURE_QA_CAPTURE_DIR=${quote(paths.capture)}`,
			`exec ${quote(fakeClaudeSource)} "$@"`,
			"",
		].join("\n"),
		{ mode: 0o755 },
	);
	fs.chmodSync(fakeClaudeBin, 0o755);

	// Ensure login-shell PATH resolution (including after macOS path_helper in
	// /etc/zprofile) puts the fake terminal provider ahead of any system binary.
	const pathExport = `export PATH=${quote(paths.fakeBin)}:"$PATH"\n`;
	for (const profile of [".zprofile", ".profile", ".bash_profile"]) {
		fs.writeFileSync(path.join(paths.home, profile), pathExport, { mode: 0o600 });
	}

	const env = isolatedEnv(paths);
	for (const args of [
		["init", "-q"],
		["commit", "-q", "--allow-empty", "-m", "init"],
	]) {
		const git = spawnSync("git", ["-c", "user.email=qa@example.invalid", "-c", "user.name=qa", ...args], {
			cwd: paths.project,
			env,
			encoding: "utf8",
		});
		if (git.status !== 0) {
			throw new Error(`git ${args[0]} failed: ${(git.stderr || "").trim()}`);
		}
	}
	fs.writeFileSync(
		path.join(paths.home, ".claude.json"),
		`${JSON.stringify({ projects: { [fs.realpathSync(paths.project)]: { hasTrustDialogAccepted: true } } })}\n`,
		{ mode: 0o600 },
	);
}

async function phaseBefore(rootDir, appDir, evidenceDir) {
	const paths = rootPaths(rootDir);
	const cli = installedCliPaths(paths);
	const previousVersion = appDir
		? readBundleInfo(appDir).CFBundleShortVersionString ?? null
		: null;

	await runDurePastRecovering(paths, cli, [
		"projects",
		"register",
		PROJECT_ID,
		"--path",
		paths.project,
		"--json",
	]);

	const run = await runDurePastRecovering(paths, cli, [
		"run",
		"--project",
		PROJECT_ID,
		"--no-worktree",
		"--runtime",
		"terminal",
		"--skip-permissions",
		"--no-parent",
		"--name",
		"before-terminal",
		"--json",
		"ok before-terminal",
	]);
	const summary = run.json?.summary ?? {};
	if (summary.state !== "succeeded" || !summary.sessionId || !summary.agentId) {
		throw new Error(`before-terminal failed to start: ${run.stdout.slice(0, 1000)}`);
	}
	const client = await loadLocalBackendClient(paths, cli);
	const { row } = await waitForHealthySession(
		client,
		{
			agentId: summary.agentId,
			sessionId: summary.sessionId,
			workspaceId: summary.workspaceId,
		},
		"before-terminal",
	);
	const record = {
		agentId: summary.agentId,
		sessionId: summary.sessionId,
		workspaceId: summary.workspaceId ?? row.workspace_id,
		hostPid: row.host_process.process_id,
		hostLaunchMode: row.hostLaunchMode ?? null,
		previousVersion,
	};
	fs.writeFileSync(paths.beforeRecord, `${JSON.stringify(record, null, 2)}\n`, { mode: 0o600 });
	if (evidenceDir) {
		fs.mkdirSync(evidenceDir, { recursive: true });
		fs.writeFileSync(
			path.join(evidenceDir, "session-check.json"),
			`${JSON.stringify(record, null, 2)}\n`,
		);
	}
	console.log(
		`Started pre-update terminal agent (${record.sessionId}, Host PID ${record.hostPid}, hostLaunchMode=${record.hostLaunchMode ?? "none"}) on Dure ${previousVersion ?? "previous"}.`,
	);
}

async function phaseAfter(rootDir, appDir, evidenceDir) {
	if (!appDir) {
		throw new Error("--app is required for --phase after");
	}
	const paths = rootPaths(rootDir);
	const cli = installedCliPaths(paths);
	const before = JSON.parse(fs.readFileSync(paths.beforeRecord, "utf8"));

	// Reconcile backend-profiles.json with the new release's running backend.
	await runDurePastRecovering(paths, cli, ["projects", "list", "--json"]);

	// Install the fake Claude Agent SDK runtime matching the new release's SDK metadata.
	const fakeRuntime = await installFakeClaudeChatRuntime(paths, cli);

	// Start one new terminal agent and one new Chat agent under the new release.
	const terminalRun = await runDurePastRecovering(paths, cli, [
		"run",
		"--project",
		PROJECT_ID,
		"--no-worktree",
		"--runtime",
		"terminal",
		"--skip-permissions",
		"--no-parent",
		"--name",
		"after-terminal",
		"--json",
		"ok after-terminal",
	]);
	const terminalSummary = terminalRun.json?.summary ?? {};
	if (
		terminalSummary.state !== "succeeded" ||
		terminalSummary.interactionProfile !== "native_cli" ||
		!terminalSummary.sessionId
	) {
		throw new Error(`after-terminal failed to start: ${terminalRun.stdout.slice(0, 1000)}`);
	}
	const afterTerminal = {
		agentId: terminalSummary.agentId,
		sessionId: terminalSummary.sessionId,
		workspaceId: terminalSummary.workspaceId,
	};

	const chatRun = await runDurePastRecovering(paths, cli, [
		"run",
		"--project",
		PROJECT_ID,
		"--no-worktree",
		"--runtime",
		"chat",
		"--skip-permissions",
		"--no-parent",
		"--name",
		"after-chat",
		"--json",
		"ok after-chat",
	]);
	const chatSummary = chatRun.json?.summary ?? {};
	if (
		chatSummary.state !== "succeeded" ||
		chatSummary.interactionProfile !== "structured_protocol" ||
		!chatSummary.agentId
	) {
		throw new Error(`after-chat failed to start: ${chatRun.stdout.slice(0, 1000)}`);
	}
	const afterChat = {
		agentId: chatSummary.agentId,
		sessionId: chatSummary.sessionId ?? null,
		workspaceId: chatSummary.workspaceId ?? null,
	};

	const client = await loadLocalBackendClient(paths, cli);
	await waitForHealthySession(client, afterTerminal, "after-terminal");
	const { sessions } = await waitForHealthySession(client, afterChat, "after-chat");

	// Read macos_local_network.status when advertised by this backend.
	let localNetworkStatus = null;
	if (client.profile.expected?.capabilities?.includes("macos_local_network.v1")) {
		localNetworkStatus = await client.request(
			"macos_local_network.status",
			["macos_local_network.v1"],
			{ schemaVersion: 1 },
			15_000,
		);
	}

	const diagnosticsResult = runDure(paths, cli, ["diagnostics", "--json"]);
	const diagnostics = diagnosticsResult.json;
	if (!diagnostics) {
		throw new Error(`dure diagnostics --json produced invalid JSON: ${diagnosticsResult.stdout.slice(0, 500)}`);
	}

	const info = readBundleInfo(appDir);
	const appExe = path.join(appDir, "Contents", "MacOS", info.CFBundleExecutable || "dure");
	const appUsesSharedLibrary = fs.existsSync(path.join(appDir, APP_LIBRARY_RELATIVE_PATH));
	const appUuid = readBuildUuid(appExe);
	const starterFallbacks = countStarterFallbackLines(paths.discovery);
	const backendFallbacks = countBackendStarterFallbacks(paths.dureHome);

	const evaluation = evaluateUpdateSessionCheck({
		before,
		afterTerminal,
		afterChat,
		sessions,
		diagnostics,
		localNetworkStatus,
		appUsesSharedLibrary,
		appUuid,
		starterFallbacks,
		backendFallbacks,
	});

	const evidencePayload = {
		version: info.CFBundleShortVersionString ?? null,
		macosVersion: os.release(),
		fakeChatRuntime: fakeRuntime,
		evaluation,
		starterFallbacks,
		backendFallbacks,
	};
	if (evidenceDir) {
		fs.mkdirSync(evidenceDir, { recursive: true });
		fs.writeFileSync(
			path.join(evidenceDir, "session-check.json"),
			`${JSON.stringify(evidencePayload, null, 2)}\n`,
		);
	}

	if (!evaluation.ok) {
		throw new Error(`post-update session check failed:\n- ${evaluation.failures.join("\n- ")}`);
	}

	const s = evaluation.summary;
	console.log(
		`Post-update session check passed on Dure ${info.CFBundleShortVersionString ?? "current"}: ` +
			`pre-update agent survived (PID ${s.beforeAgent.survivedPid}, health=${s.beforeAgent.health}), ` +
			`backend=${s.backend.launchMode}${s.backend.starterBuild ? ` (${s.backend.starterBuild})` : ""}, ` +
			`terminal=${s.afterTerminal.hostLaunchMode} (PID ${s.afterTerminal.hostPid}), ` +
			`chat=${s.afterChat.hostLaunchMode} (PID ${s.afterChat.hostPid}), ` +
			`fallbacks=0 (hmux=0, backend=0).`,
	);
}

async function main() {
	const { values } = parseArgs({
		allowPositionals: false,
		options: {
			phase: { type: "string" },
			root: { type: "string" },
			app: { type: "string" },
			evidence: { type: "string" },
		},
	});
	if (!values.phase || !values.root) {
		throw new Error(
			"usage: macos-release-session-check.mjs --phase prepare|before|after --root <dir> [--app <Dure.app>] [--evidence <dir>]",
		);
	}
	if (values.phase === "prepare") {
		phasePrepare(values.root);
		return;
	}
	if (values.phase === "before") {
		await phaseBefore(values.root, values.app, values.evidence);
		return;
	}
	if (values.phase === "after") {
		await phaseAfter(values.root, values.app, values.evidence);
		return;
	}
	throw new Error(`unknown --phase: ${values.phase}`);
}

const isEntrypoint =
	process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isEntrypoint) {
	main().catch((error) => {
		console.error(error instanceof Error ? error.message : String(error));
		process.exitCode = 1;
	});
}
