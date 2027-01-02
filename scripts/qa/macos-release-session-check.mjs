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
//                    Host instance ID, and pre-update fallback baseline. If
//                    the previous release itself cannot start an agent, records
//                    `skipped: true` and exits 0 so a broken previous release
//                    cannot block the release that fixes it; `--phase after`
//                    then omits only the survival check and still enforces all
//                    new-release launchd_starter and fallback checks.
//   --phase after    After Dure.app is swapped and the new release's backend is
//                    running, verifies pre-update agent survival (unless
//                    skipped), backend starter status (and shared-executable
//                    UUID), new terminal and Chat launchd_starter launches,
//                    and 0 new fallbacks.
//
// Failures inside this script end stderr with a single classified line:
//   session check failed [old-agent-lost]: ...
//   session check failed [without-starter]: ...
//   session check failed [test-setup]: ...
// Note: failures in macos-release-launch-check.sh or macos-package-smoke.sh
// (downloads, app crash, backend reconcile failure) print their own error/app
// log tail without this prefix, and `[test-setup]` can also reflect a real
// defect (such as a release that cannot start a terminal or Chat at all), so
// `[test-setup]` still needs inspection before re-running the check.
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
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import {
	APP_LIBRARY_RELATIVE_PATH,
	readBuildUuid,
	readBundleInfo,
} from "../lib/macos-session-starter.mjs";
import {
	classifySessionPollTimeout,
	countBackendStarterFallbacks,
	countStarterFallbackLines,
	evaluateUpdateSessionCheck,
	findSessionRow,
	formatSessionCheckFailureLine,
	parseJsonOutput,
	positivePid,
} from "./lib/macos-release-session-eval.mjs";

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

class ClassifiedFailure extends Error {
	constructor(categories, detail, details = "") {
		super(details ? `${details}\n${formatSessionCheckFailureLine(categories, detail)}` : formatSessionCheckFailureLine(categories, detail));
		this.categories = categories;
		this.summaryLine = formatSessionCheckFailureLine(categories, detail);
	}
}
const PROJECT_ID = "qa";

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
		"HEBBIAN_HMUX_BIN",
		"HMUX_RUNTIME",
		"HMUX_RUNTIME_DIAGNOSTICS",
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
			return { capabilities, sessions, matched, timedOut: false };
		}
		await delay(SESSION_POLL_INTERVAL_MS);
	}
	const missing = targets.map(({ label, target }) => {
		const row = findSessionRow(lastSnapshot, target);
		return `${label}: ${row ? `health=${row.health} pid=${row.host_process?.process_id}` : "missing"}`;
	});
	const error = new Error(
		`sessions did not all reach healthy state within ${SESSION_POLL_TIMEOUT_MS}ms (${missing.join("; ")})`,
	);
	error.lastSnapshot = lastSnapshot;
	error.lastCapabilities = lastCapabilities;
	throw error;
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
		// If the already-shipped previous release cannot start an agent, do not
		// block the new release that may be shipping the fix: skip only the
		// survival check while still recording the fallback baseline and
		// keeping all new-release launchd_starter and fallback checks strict.
		const reasonText = error instanceof Error ? error.message : String(error);
		const skipReason = (reasonText.split(/\r?\n/u)[0] ?? reasonText).trim().slice(0, 300);
		const starterFallbacks = countStarterFallbackLines(paths.discovery);
		const backendFallbacks = countBackendStarterFallbacks(paths.dureHome);
		const skippedRecord = {
			skipped: true,
			skipReason,
			previousVersion,
			fallbacks: {
				hmuxStarterFallbackCount: starterFallbacks.count,
				backendRanWithoutStarterCount: backendFallbacks.count,
			},
		};
		fs.writeFileSync(paths.beforeRecord, `${JSON.stringify(skippedRecord, null, 2)}\n`, {
			mode: 0o600,
		});
		writeEvidence(evidenceDir, {
			phase: "before",
			...skippedRecord,
			error: reasonText,
			starterFallbacks,
			backendFallbacks,
		});
		console.warn(
			`WARNING: pre-update agent could not start on previous release Dure ${previousVersion ?? "previous"} (${skipReason}); skipping survival check only — post-update launchd_starter and fallback checks will still run.`,
		);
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
		// Reconcile backend-profiles.json with the new release's running backend
		// and register the disposable project if --phase before skipped before
		// registration succeeded.
		const listedProjects = await runDurePastRecovering(paths, cli, ["projects", "list", "--json"]);
		const registeredProjects = Array.isArray(listedProjects.json?.projects)
			? listedProjects.json.projects
			: [];
		if (!registeredProjects.some((project) => project?.id === PROJECT_ID)) {
			await runDurePastRecovering(paths, cli, [
				"projects",
				"register",
				PROJECT_ID,
				"--path",
				paths.project,
				"--json",
			]);
		}
		fakeRuntime = installFakeClaudeChatRuntime(paths, cli);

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

		const pollTargets = [
			...(before.skipped ? [] : [{ label: "before-terminal", target: before }]),
			{ label: "after-terminal", target: afterTerminal },
			{ label: "after-chat", target: afterChat },
		];
		let observed;
		try {
			observed = await waitForAllHealthySessions(paths, cli, pollTargets);
		} catch (error) {
			const lastSnapshot = Array.isArray(error?.lastSnapshot) ? error.lastSnapshot : [];
			const lastCapabilities = Array.isArray(error?.lastCapabilities) ? error.lastCapabilities : [];
			const classification = classifySessionPollTimeout({
				before,
				afterTerminal,
				afterChat,
				sessions: lastSnapshot,
			});
			if (classification.onlyBeforeUnhealthy) {
				// Both new sessions are healthy; continue into full evaluation so
				// old-agent-lost (and any without-starter defect) are reported
				// cleanly with diagnostics and fallback counts.
				observed = { capabilities: lastCapabilities, sessions: lastSnapshot };
			} else {
				throw new ClassifiedFailure(
					classification.categories,
					error instanceof Error ? error.message : String(error),
				);
			}
		}
		sessions = observed.sessions;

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
			throw new ClassifiedFailure(
				evaluation.categories,
				evaluation.failures.join("; "),
				`post-update session check failed:\n- ${evaluation.failures.join("\n- ")}`,
			);
		}

		const s = evaluation.summary;
		const survivalNote = s.beforeAgent.skipped
			? `pre-update survival skipped (${s.beforeAgent.skipReason ?? "previous release could not start an agent"})`
			: `pre-update agent survived (PID ${s.beforeAgent.survivedPid}, health=${s.beforeAgent.health})`;
		console.log(
			`Post-update session check passed on Dure ${info.CFBundleShortVersionString ?? "current"}: ` +
				`${survivalNote}, ` +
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
		if (error instanceof ClassifiedFailure) {
			console.error(error.message);
		} else {
			const text = error instanceof Error ? error.message : String(error);
			const firstLine = text.split(/\r?\n/u)[0] ?? text;
			if (text.includes("\n")) console.error(text);
			console.error(formatSessionCheckFailureLine(["test-setup"], firstLine));
		}
		process.exitCode = 1;
	});
}
