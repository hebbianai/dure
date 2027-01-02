// Pure evaluation, session-row matching, JSON output parsing, and fallback log
// counters for scripts/qa/macos-release-session-check.mjs (#4060).
import fs from "node:fs";
import path from "node:path";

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

export function positivePid(value) {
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

/**
 * Formats the final single-line failure summary printed by
 * `macos-release-session-check.mjs` so release watchers can immediately tell
 * an old agent lost, a launch without the starter, and a test-setup hiccup
 * apart from the last line of `launch.log`.
 */
export function formatSessionCheckFailureLine(categories, detail) {
	const unique = [...new Set(categories.filter(Boolean))];
	const tag = unique.length > 0 ? unique.join(", ") : "test-setup";
	const singleLine = String(detail ?? "")
		.replace(/\s+/gu, " ")
		.trim()
		.slice(0, 300);
	return `session check failed [${tag}]: ${singleLine || "see session-check.json"}`;
}

/**
 * Classifies a `waitForAllHealthySessions` timeout so a pre-update agent that
 * is still alive as a process (or already dead) but missing/unhealthy in the
 * updated backend's `sessions.list` is labelled `[old-agent-lost]` rather than
 * `[test-setup]`.
 */
export function classifySessionPollTimeout({
	before,
	afterTerminal,
	afterChat,
	sessions,
	isProcessAlive = defaultIsProcessAlive,
}) {
	const hasBefore = Boolean(before && !before.skipped);
	const termRow = findSessionRow(sessions, afterTerminal);
	const chatRow = findSessionRow(sessions, afterChat);
	const newSessionsHealthy =
		Boolean(termRow && termRow.health === "healthy" && positivePid(termRow?.host_process?.process_id)) &&
		Boolean(chatRow && chatRow.health === "healthy" && positivePid(chatRow?.host_process?.process_id));
	if (!hasBefore) {
		return {
			categories: ["test-setup"],
			onlyBeforeUnhealthy: false,
		};
	}
	const beforeAlive = before.hostPid ? isProcessAlive(before.hostPid) : false;
	const beforeRow = findSessionRow(sessions, before);
	const beforeHealthy = Boolean(
		beforeRow &&
			beforeRow.health === "healthy" &&
			positivePid(beforeRow?.host_process?.process_id) === before.hostPid &&
			(!before.hostInstanceId || beforeRow.host_instance_id === before.hostInstanceId),
	);
	if (newSessionsHealthy && !beforeHealthy) {
		return {
			categories: ["old-agent-lost"],
			onlyBeforeUnhealthy: true,
		};
	}
	if (!beforeAlive) {
		return {
			categories: newSessionsHealthy ? ["old-agent-lost"] : ["old-agent-lost", "test-setup"],
			onlyBeforeUnhealthy: newSessionsHealthy,
		};
	}
	return {
		categories: ["test-setup"],
		onlyBeforeUnhealthy: false,
	};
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
	const entries = [];
	const recordFailure = (category, message) => entries.push({ category, message });
	const survivalSkipped = Boolean(before?.skipped);
	const beforeRow = survivalSkipped ? null : findSessionRow(sessions, before);
	const afterTerminalRow = findSessionRow(sessions, afterTerminal);
	const afterChatRow = findSessionRow(sessions, afterChat);

	// 1. Agent started before the update survives with the exact same live Host
	//    PID and Host instance ID (skipped only when previous_tag itself could
	//    not start an agent in --phase before).
	const beforeCurrentPid = positivePid(beforeRow?.host_process?.process_id);
	const beforeCurrentInstanceId = beforeRow?.host_instance_id ?? null;
	const beforeAlive = !survivalSkipped && before?.hostPid ? isProcessAlive(before.hostPid) : null;
	if (!survivalSkipped) {
		if (!beforeRow) {
			recordFailure(
				"old-agent-lost",
				`pre-update agent ${before?.sessionId ?? before?.agentId ?? "unknown"} is missing from sessions.list after update`,
			);
		} else {
			if (beforeRow.health !== "healthy") {
				recordFailure("old-agent-lost", `pre-update agent health is ${beforeRow.health}, expected healthy`);
			}
			if (beforeCurrentPid !== before.hostPid) {
				recordFailure(
					"old-agent-lost",
					`pre-update agent Host PID changed from ${before.hostPid} to ${beforeCurrentPid}`,
				);
			}
			if (before.hostInstanceId && beforeCurrentInstanceId !== before.hostInstanceId) {
				recordFailure(
					"old-agent-lost",
					`pre-update agent host_instance_id changed from ${before.hostInstanceId} to ${beforeCurrentInstanceId}`,
				);
			}
		}
		if (!beforeAlive) {
			recordFailure("old-agent-lost", `pre-update agent Host PID ${before?.hostPid} is no longer alive after update`);
		}
	}

	// 2. Backend runs under the verified session starter (and matches shared-executable UUID).
	const backendLaunchMode = diagnostics?.runtimeIdentity?.backend?.launchMode ?? null;
	if (backendLaunchMode !== "launchd_starter") {
		recordFailure(
			"without-starter",
			`diagnostics backend launchMode is ${backendLaunchMode ?? "missing"}, expected launchd_starter`,
		);
	}
	const expectedUuid = normalizeUuid(appUuid);
	const observedStarterUuid = normalizeUuid(localNetworkStatus?.starterBuild);
	if (localNetworkStatus === null) {
		if (appUsesSharedLibrary) {
			recordFailure(
				"without-starter",
				"macos_local_network.v1 capability/status is missing on a shared-executable release",
			);
		}
	} else {
		if (localNetworkStatus?.underStarter !== true) {
			recordFailure(
				"without-starter",
				`macos_local_network.status underStarter is ${String(localNetworkStatus?.underStarter)}, expected true`,
			);
		}
		if (appUsesSharedLibrary) {
			if (!expectedUuid || observedStarterUuid !== expectedUuid) {
				recordFailure(
					"without-starter",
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
			recordFailure(
				"test-setup",
				`${label} (${target?.agentId ?? target?.sessionId ?? "unknown"}) is missing from sessions.list`,
			);
			return { hostPid: null, hostLaunchMode: null, diagnosticsLaunchMode: null };
		}
		const hostPid = positivePid(row?.host_process?.process_id);
		const hostLaunchMode = row?.hostLaunchMode ?? null;
		if (row.health !== "healthy") {
			recordFailure("test-setup", `${label} health is ${row.health}, expected healthy`);
		}
		if (hostLaunchMode !== "launchd_starter") {
			recordFailure(
				"without-starter",
				`${label} hostLaunchMode is ${hostLaunchMode ?? "missing"}, expected launchd_starter`,
			);
		}
		if (!hostPid) {
			recordFailure("test-setup", `${label} has no positive host_process.process_id`);
			return { hostPid: null, hostLaunchMode, diagnosticsLaunchMode: null };
		}
		const diagEntry = diagnosticSessions.find((entry) => entry?.processId === hostPid);
		const diagnosticsLaunchMode = diagEntry?.launchMode ?? null;
		if (diagnosticsLaunchMode !== "launchd_starter") {
			recordFailure(
				"without-starter",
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
		recordFailure(
			"test-setup",
			`new terminal and new Chat unexpectedly share Host PID ${terminalObserved.hostPid}`,
		);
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
		recordFailure(
			"without-starter",
			`expected 0 new Hmux starter fallbacks after update, found ${newHmuxFallbacks} (total ${totalHmuxFallbacks}, before ${baselineHmux})`,
		);
	}
	if (newBackendFallbacks !== 0) {
		recordFailure(
			"without-starter",
			`expected 0 new backend ran_without_starter events after update, found ${newBackendFallbacks} (total ${totalBackendFallbacks}, before ${baselineBackend})`,
		);
	}

	const failures = entries.map((entry) => entry.message);
	const categories = [...new Set(entries.map((entry) => entry.category))];
	const failureLine =
		entries.length > 0 ? formatSessionCheckFailureLine(categories, failures.join("; ")) : null;

	return {
		ok: entries.length === 0,
		categories,
		failureLine,
		failures,
		summary: {
			beforeAgent: {
				skipped: survivalSkipped,
				...(survivalSkipped ? { skipReason: before?.skipReason ?? null } : {}),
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
