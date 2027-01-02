#!/usr/bin/env node
// Verifies macOS session-starter launches and agent survival across a packaged
// release update inside scripts/qa/macos-release-launch-check.sh (#4060):
//
//   --phase prepare  Prepares the disposable update root before the previous
//                    release starts: fake terminal Claude on PATH and in login
//                    shell profiles, a disposable Git repository, and Claude
//                    trust state so no real provider or account is ever used.
//   --phase before   Starts one terminal agent under the previous release's
//                    running backend and records its session, live Host PID,
//                    Host instance ID, and pre-update fallback baseline.
//   --phase after    After Dure.app is swapped and the new release's backend is
//                    running:
//                      1. Verifies the agent started before the update is still
//                         healthy with the exact same live Host PID and instance
//                         ID.
//                      2. Verifies the new backend runs under the verified
//                         session starter (and requires macos_local_network.v1
//                         with starterBuild matching Dure.app's build UUID in
//                         the shared-executable layout).
//                      3. Installs the fake Claude Agent SDK runtime using the
//                         packaged CLI's own Node, starts one new terminal agent
//                         and one new Chat agent, and verifies both report
//                         hostLaunchMode=launchd_starter in sessions.list and
//                         launchMode=launchd_starter in `dure diagnostics --json`.
//                      4. Verifies 0 new Hmux starter fallbacks and 0 new
//                         backend `ran_without_starter` fallbacks after the
//                         update.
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

const FAKE_TERMINAL_CLAUDE_PATH = fileURLToPath(new URL("./fake-provider/claude", import.meta.url));
const FAKE_CHAT_SDK_FIXTURE_PATH = fileURLToPath(
	new URL("../../crates/dure-app/control-plane/tests/fixtures/fake-claude-agent-sdk-cli.mjs", import.meta.url),
);

const SESSIONS_LIST_MAX_ITEMS = 128;
const SESSIONS_LIST_PROBE_BUDGET_MS = 5_000;
const SESSION_POLL_TIMEOUT_MS = 90_000;
const SESSION_POLL_INTERVAL_MS = 1_500;
const RECOVERING_ATTEMPTS = 30;
const RECOVERING_RETRY_MS = 3_000;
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

	// 1. Agent started before the update survives with the exact same live Host
	//    PID and Host instance ID.
	const beforeCurrentPid = positivePid(beforeRow?.host_process?.process_id);
	const beforeCurrentInstanceId = beforeRow?.host_instance_id ?? null;
	const beforeAlive = before?.hostPid ? isProcessAlive(before.hostPid) : false;
	if (!beforeRow) {
		failures.push(
			`pre-update agent ${before?.sessionId ?? before?.agentId ?? "unknown"} is missing from sessions.list after update`,
		);
	} else {
		if (beforeRow.health !== "healthy") {
			failures.push(`pre-update agent health is ${beforeRow.health}, expected healthy`);
		}
		if (beforeCurrentPid !== before.hostPid) {
			failures.push(`pre-update agent Host PID changed from ${before.hostPid} to ${beforeCurrentPid}`);
		}
		if (before.hostInstanceId && beforeCurrentInstanceId !== before.hostInstanceId) {
			failures.push(
				`pre-update agent host_instance_id changed from ${before.hostInstanceId} to ${beforeCurrentInstanceId}`,
			);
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
	if (localNetworkStatus === null) {
		if (appUsesSharedLibrary) {
			failures.push("macos_local_network.v1 capability/status is missing on a shared-executable release");
		}
	} else {
		if (localNetworkStatus?.underStarter !== true) {
			failures.push(
				`macos_local_network.status underStarter is ${String(localNetworkStatus?.underStarter)}, expected true`,
			);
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

	// 4. Zero NEW Hmux and backend starter fallbacks after the update (baseline
	//    from previous_tag is excluded so a release fixing a fallback bug in
	//    previous_tag is not failed by previous_tag's log entries).
	const baselineHmux = before?.fallbacks?.hmuxStarterFallbackCount ?? 0;
	const baselineBackend = before?.fallbacks?.backendRanWithoutStarterCount ?? 0;
	const totalHmuxFallbacks = starterFallbacks?.count ?? 0;
	const totalBackendFallbacks = backendFallbacks?.count ?? 0;
	const newHmuxFallbacks = Math.max(0, totalHmuxFallbacks - baselineHmux);
	const newBackendFallbacks = Math.max(0, totalBackendFallbacks - baselineBackend);
	if (newHmuxFallbacks !== 0) {
		failures.push(
			`expected 0 new Hmux starter fallbacks after update, found ${newHmuxFallbacks} (total ${totalHmuxFallbacks}, before ${baselineHmux})`,
		);
	}
	if (newBackendFallbacks !== 0) {
		failures.push(
			`expected 0 new backend ran_without_starter events after update, found ${newBackendFallbacks} (total ${totalBackendFallbacks}, before ${baselineBackend})`,
		);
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
				hostInstanceId: before?.hostInstanceId ?? null,
				survivedHostInstanceId: beforeCurrentInstanceId,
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
				hmuxStarterFallbackCount: newHmuxFallbacks,
				backendRanWithoutStarterCount: newBackendFallbacks,
				hmuxTotal: totalHmuxFallbacks,
				hmuxBefore: baselineHmux,
				backendTotal: totalBackendFallbacks,
				backendBefore: baselineBackend,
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
	for (const key of [
		"HMUX_SESSION_ID",
		"HMUX_WORKSPACE_ID",
		"DURE_AGENT_ID",
		"DURE_APP_CHANNEL",
		"DURE_BACKEND_PROFILE",
		"DURE_CONTROL_PLANE_BIN",
		"DURE_HMUX_BIN",
		"DURE_HMUX_RUNTIME_BIN",
		"HMUX_RUNTIME",
		"HEBBIAN_HMUX_RUNTIME",
		"HMUX_INSTALL_DIR",
	]) {
		delete env[key];
	}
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

function formatCommandFailure(args, result) {
	const parts = [`dure ${args.join(" ")} failed (exit ${result.status ?? result.signal})`];
	if (result.error?.message) parts.push(`error: ${result.error.message}`);
	if (result.stderr?.trim()) parts.push(`stderr: ${result.stderr.trim().slice(0, 1500)}`);
	if (result.stdout?.trim()) parts.push(`stdout: ${result.stdout.trim().slice(0, 2500)}`);
	return parts.join("\n");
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
	const outcome = { status: result.status, signal: result.signal, error: result.error, stdout, stderr, json };
	if (!allowFailure && (result.error || result.status !== 0)) {
		throw new Error(formatCommandFailure(args, outcome));
	}
	return outcome;
}

async function runDurePastRecovering(paths, cli, args) {
	let last;
	for (let attempt = 1; attempt <= RECOVERING_ATTEMPTS; attempt += 1) {
		last = runDure(paths, cli, args, { allowFailure: true });
		if (!last.error && last.status === 0) return last;
		const recovering =
			last.stdout.includes('"recovering"') ||
			last.stderr.includes("recovering") ||
			last.json?.error?.code === "recovering";
		if (!recovering || attempt === RECOVERING_ATTEMPTS) {
			throw new Error(formatCommandFailure(args, last));
		}
		await delay(RECOVERING_RETRY_MS);
	}
	return last;
}

/**
 * Runs a small inline module under the packaged CLI's own `cli.node` so it
 * matches the bundled runtime's exact Node version and module tree.
 */
function runWithPackagedNode(paths, cli, source, argv = []) {
	const result = spawnSync(cli.node, ["--input-type=module", "-e", source, ...argv], {
		env: isolatedEnv(paths, cli.bin),
		cwd: paths.project,
		encoding: "utf8",
		timeout: COMMAND_TIMEOUT_MS,
		maxBuffer: 32 * 1024 * 1024,
	});
	const stdout = result.stdout ?? "";
	const stderr = result.stderr ?? "";
	if (result.error || result.status !== 0) {
		throw new Error(
			`packaged node helper failed (exit ${result.status ?? result.signal}): ${(stderr || stdout || result.error?.message || "").trim().slice(0, 2000)}`,
		);
	}
	const json = parseJsonOutput(stdout);
	if (json === null) {
		throw new Error(`packaged node helper produced invalid JSON: ${stdout.slice(0, 500)}`);
	}
	return json;
}

function queryLocalBackend(paths, cli, operation, requiredCapabilities, body, deadlineMs = 30_000) {
	const helper = `
import path from "node:path";
import { pathToFileURL } from "node:url";

const [cliBin, operation, capsJson, bodyJson, deadlineStr] = process.argv.slice(1);
const { recordedManagedLocalProfile } = await import(pathToFileURL(path.join(cliBin, "lib", "local-backend.mjs")).href);
const { performBackendProfileRequest } = await import(pathToFileURL(path.join(cliBin, "lib", "backend-transport.mjs")).href);
const profile = recordedManagedLocalProfile(process.env);
if (!profile) {
  throw new Error("no recorded managed local backend profile after CLI reconciliation");
}
const capabilities = profile.expected?.capabilities ?? [];
const required = JSON.parse(capsJson);
const response = await performBackendProfileRequest(
  profile,
  { operation, requiredCapabilities: required, body: JSON.parse(bodyJson) },
  { deadlineMs: Number(deadlineStr), environment: process.env },
);
process.stdout.write(JSON.stringify({ capabilities, response }) + "\\n");
`;
	const { capabilities, response } = runWithPackagedNode(paths, cli, helper, [
		cli.bin,
		operation,
		JSON.stringify(requiredCapabilities),
		JSON.stringify(body),
		String(deadlineMs),
	]);
	if (response?.kind !== "dure.backend.result") {
		throw new Error(
			`backend ${operation} returned ${response?.kind ?? "unknown"}: ${JSON.stringify(response?.error ?? response).slice(0, 500)}`,
		);
	}
	const liveCapabilities = Array.isArray(response.backend?.capabilities)
		? response.backend.capabilities
		: capabilities;
	return { capabilities: liveCapabilities, result: response.result };
}

function listBackendSessions(paths, cli) {
	const { capabilities, result } = queryLocalBackend(
		paths,
		cli,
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
	return { capabilities, sessions: result.sessions };
}

/**
 * Polls `sessions.list` until EVERY target in `targets` is simultaneously
 * `health === "healthy"` with a positive Host PID in the same snapshot.
 */
async function waitForAllHealthySessions(paths, cli, targets) {
	const deadline = Date.now() + SESSION_POLL_TIMEOUT_MS;
	let lastSnapshot = [];
	let lastCapabilities = [];
	while (Date.now() < deadline) {
		const { capabilities, sessions } = listBackendSessions(paths, cli);
		lastSnapshot = sessions;
		lastCapabilities = capabilities;
		const matched = targets.map(({ label, target }) => ({
			label,
			row: findSessionRow(sessions, target),
		}));
		if (
			matched.every(
				({ row }) => row && row.health === "healthy" && positivePid(row?.host_process?.process_id),
			)
		) {
			return { capabilities, sessions, matched };
		}
		await delay(SESSION_POLL_INTERVAL_MS);
	}
	const missing = targets.map(({ label, target }) => {
		const row = findSessionRow(lastSnapshot, target);
		return `${label}: ${row ? `health=${row.health} pid=${row.host_process?.process_id}` : "missing"}`;
	});
	throw new Error(
		`sessions did not all reach healthy state within ${SESSION_POLL_TIMEOUT_MS}ms (${missing.join("; ")})`,
	);
}

/**
 * Installs the fake Claude Agent SDK runtime into `$DURE_HOME/runtimes/claude-code`
 * using the packaged CLI's own `cli.node` so `sdk-runtime.mjs`'s Node version
 * check always matches the installed release.
 */
function installFakeClaudeChatRuntime(paths, cli) {
	if (!fs.existsSync(FAKE_CHAT_SDK_FIXTURE_PATH)) {
		throw new Error(`missing fake Claude Agent SDK fixture at ${FAKE_CHAT_SDK_FIXTURE_PATH}`);
	}
	const runtimesDir = path.join(paths.dureHome, "runtimes");
	const runtimeRoot = path.join(runtimesDir, "claude-code");
	fs.mkdirSync(runtimeRoot, { mode: 0o700, recursive: true });
	fs.chmodSync(runtimesDir, 0o700);
	fs.chmodSync(runtimeRoot, 0o700);

	const wrapper = path.join(paths.fakeBin, "fake-claude-sdk");
	const helper = `
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

const [cliBin, cliNode, fixturePath, wrapperPath, runtimeRoot] = process.argv.slice(1);
const driverDir = path.join(cliBin, "provider-drivers", "claude");
const { loadPinnedClaudeSdkRuntime } = await import(pathToFileURL(path.join(driverDir, "sdk-runtime.mjs")).href);
const { claudeRuntimeTarget, installClaudeRuntimeArtifact } = await import(
  pathToFileURL(path.join(driverDir, "claude-runtime-artifact.mjs")).href
);
const sdk = await loadPinnedClaudeSdkRuntime();
const quote = (value) => "'" + String(value).replaceAll("'", "'\\\\''") + "'";
fs.writeFileSync(
  wrapperPath,
  [
    "#!/bin/sh",
    "export DURE_FAKE_CLAUDE_CODE_VERSION=" + quote(sdk.metadata.claudeCodeVersion),
    "exec " + quote(cliNode) + " " + quote(fixturePath) + ' "$@"',
    "",
  ].join("\\n"),
  { mode: 0o700 },
);
fs.chmodSync(wrapperPath, 0o700);
await installClaudeRuntimeArtifact({
  claudeCodeVersion: sdk.metadata.claudeCodeVersion,
  runtimeRoot,
  sdkVersion: sdk.metadata.sdkVersion,
  sourceExecutable: wrapperPath,
  target: claudeRuntimeTarget(),
});
process.stdout.write(JSON.stringify({
  claudeCodeVersion: sdk.metadata.claudeCodeVersion,
  sdkVersion: sdk.metadata.sdkVersion,
}) + "\\n");
`;
	return runWithPackagedNode(paths, cli, helper, [
		cli.bin,
		cli.node,
		FAKE_CHAT_SDK_FIXTURE_PATH,
		wrapper,
		runtimeRoot,
	]);
}

function writeEvidence(evidenceDir, payload) {
	if (!evidenceDir) return;
	fs.mkdirSync(evidenceDir, { recursive: true });
	fs.writeFileSync(
		path.join(evidenceDir, "session-check.json"),
		`${JSON.stringify(payload, null, 2)}\n`,
	);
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
	if (!fs.existsSync(FAKE_TERMINAL_CLAUDE_PATH)) {
		throw new Error(`missing fake terminal Claude provider at ${FAKE_TERMINAL_CLAUDE_PATH}`);
	}
	const quote = (value) => `'${String(value).replaceAll("'", "'\\''")}'`;
	const fakeClaudeBin = path.join(paths.fakeBin, "claude");
	fs.writeFileSync(
		fakeClaudeBin,
		[
			"#!/bin/bash",
			`export DURE_QA_CAPTURE_DIR=${quote(paths.capture)}`,
			`exec ${quote(FAKE_TERMINAL_CLAUDE_PATH)} "$@"`,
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

	try {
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
			throw new Error(`before-terminal failed to start: ${run.stdout.slice(0, 2000)}`);
		}
		const { matched } = await waitForAllHealthySessions(paths, cli, [
			{
				label: "before-terminal",
				target: {
					agentId: summary.agentId,
					sessionId: summary.sessionId,
					workspaceId: summary.workspaceId,
				},
			},
		]);
		const row = matched[0].row;
		const starterFallbacks = countStarterFallbackLines(paths.discovery);
		const backendFallbacks = countBackendStarterFallbacks(paths.dureHome);
		const record = {
			agentId: summary.agentId,
			sessionId: summary.sessionId,
			workspaceId: summary.workspaceId ?? row.workspace_id,
			hostPid: row.host_process.process_id,
			hostInstanceId: row.host_instance_id ?? null,
			hostLaunchMode: row.hostLaunchMode ?? null,
			previousVersion,
			fallbacks: {
				hmuxStarterFallbackCount: starterFallbacks.count,
				backendRanWithoutStarterCount: backendFallbacks.count,
			},
		};
		fs.writeFileSync(paths.beforeRecord, `${JSON.stringify(record, null, 2)}\n`, { mode: 0o600 });
		writeEvidence(evidenceDir, record);
		console.log(
			`Started pre-update terminal agent (${record.sessionId}, Host PID ${record.hostPid}, hostLaunchMode=${record.hostLaunchMode ?? "none"}) on Dure ${previousVersion ?? "previous"}.`,
		);
	} catch (error) {
		writeEvidence(evidenceDir, {
			phase: "before",
			previousVersion,
			error: error instanceof Error ? error.message : String(error),
			starterFallbacks: countStarterFallbackLines(paths.discovery),
			backendFallbacks: countBackendStarterFallbacks(paths.dureHome),
		});
		throw error;
	}
}

async function phaseAfter(rootDir, appDir, evidenceDir) {
	if (!appDir) {
		throw new Error("--app is required for --phase after");
	}
	const paths = rootPaths(rootDir);
	const cli = installedCliPaths(paths);
	const before = JSON.parse(fs.readFileSync(paths.beforeRecord, "utf8"));
	const info = readBundleInfo(appDir);
	let fakeRuntime = null;
	let sessions = null;
	let diagnostics = null;
	let localNetworkStatus = null;
	let evaluation = null;

	try {
		// Reconcile backend-profiles.json with the new release's running backend.
		await runDurePastRecovering(paths, cli, ["projects", "list", "--json"]);

		// Install the fake Claude Agent SDK runtime matching the new release's SDK metadata.
		fakeRuntime = installFakeClaudeChatRuntime(paths, cli);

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
			throw new Error(`after-terminal failed to start: ${terminalRun.stdout.slice(0, 2000)}`);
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
			throw new Error(`after-chat failed to start: ${chatRun.stdout.slice(0, 2000)}`);
		}
		const afterChat = {
			agentId: chatSummary.agentId,
			sessionId: chatSummary.sessionId ?? null,
			workspaceId: chatSummary.workspaceId ?? null,
		};

		// Wait for all three sessions to be simultaneously healthy in one snapshot.
		const observed = await waitForAllHealthySessions(paths, cli, [
			{ label: "before-terminal", target: before },
			{ label: "after-terminal", target: afterTerminal },
			{ label: "after-chat", target: afterChat },
		]);
		sessions = observed.sessions;

		// Read macos_local_network.status when advertised by this backend.
		if (observed.capabilities.includes("macos_local_network.v1")) {
			localNetworkStatus = queryLocalBackend(
				paths,
				cli,
				"macos_local_network.status",
				["macos_local_network.v1"],
				{ schemaVersion: 1 },
				15_000,
			).result;
		}

		const diagnosticsResult = runDure(paths, cli, ["diagnostics", "--json"]);
		diagnostics = diagnosticsResult.json;
		if (!diagnostics) {
			throw new Error(
				`dure diagnostics --json produced invalid JSON: ${diagnosticsResult.stdout.slice(0, 500)}`,
			);
		}

		const appExe = path.join(appDir, "Contents", "MacOS", info.CFBundleExecutable || "dure");
		const appUsesSharedLibrary = fs.existsSync(path.join(appDir, APP_LIBRARY_RELATIVE_PATH));
		const appUuid = appUsesSharedLibrary ? readBuildUuid(appExe) : null;
		const starterFallbacks = countStarterFallbackLines(paths.discovery);
		const backendFallbacks = countBackendStarterFallbacks(paths.dureHome);

		evaluation = evaluateUpdateSessionCheck({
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

		writeEvidence(evidenceDir, {
			version: info.CFBundleShortVersionString ?? null,
			macosVersion: os.release(),
			fakeChatRuntime: fakeRuntime,
			evaluation,
			starterFallbacks,
			backendFallbacks,
		});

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
				`new fallbacks=0 (hmux=0, backend=0).`,
		);
	} catch (error) {
		if (!evaluation) {
			writeEvidence(evidenceDir, {
				phase: "after",
				version: info.CFBundleShortVersionString ?? null,
				macosVersion: os.release(),
				fakeChatRuntime: fakeRuntime,
				error: error instanceof Error ? error.message : String(error),
				sessions,
				localNetworkStatus,
				diagnosticsRuntimeIdentity: diagnostics?.runtimeIdentity ?? null,
				starterFallbacks: countStarterFallbackLines(paths.discovery),
				backendFallbacks: countBackendStarterFallbacks(paths.dureHome),
			});
		}
		throw error;
	}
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
