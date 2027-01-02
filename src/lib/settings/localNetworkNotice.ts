// Pure logic for the one-time macOS Local Network notice and the Settings
// Local network request button (#4060 Slice 3).
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import type { MacosLocalNetworkRequestResult } from "@/lib/ipc/macosLocalNetwork";
import {
	terminalPaneHostId,
	terminalPaneReferencedHostIds,
} from "@/lib/terminal/paneHostIdentity";
import { sessionKindExecutionProfile } from "@/lib/terminal/sessionKindExecutionProfile";
import { panelsFromLayout } from "@/lib/workspace/layout/layoutLifecycle";
import type { Agent, Project } from "@/types";

export type LocalNetworkAgentSample = Pick<
	Agent,
	"projectId" | "runtimeBinding" | "interactionProfile"
> &
	Partial<Pick<Agent, "sessionKind">>;

type LocalNetworkProjectSample = Pick<Project, "id" | "kind">;

function isLocalTerminalPanel(
	component: string | undefined,
	params: Record<string, unknown>,
): boolean {
	if (component !== "terminal") return false;
	if (
		terminalPaneHostId(params) !== undefined ||
		terminalPaneReferencedHostIds(params).length > 0
	) {
		return false;
	}
	return true;
}

function isLocalAgent(
	agent: LocalNetworkAgentSample,
	remoteProjects: ReadonlySet<string>,
): boolean {
	if (
		agent.sessionKind !== undefined &&
		sessionKindExecutionProfile(agent.sessionKind)?.transport !== "local"
	) {
		return false;
	}
	if (remoteProjects.has(agent.projectId)) return false;
	if (agent.runtimeBinding?.source === "ssh") return false;
	return agentBackendProfileId(agent) === "local";
}

/** Whether the person has at least one agent or terminal on this computer (not
 * only SSH agents or SSH terminals). The one-time macOS Local Network notice
 * appears only when they do (#4060). */
export function hasLocalAgentOrTerminal(
	agents: readonly LocalNetworkAgentSample[],
	layouts: Readonly<Record<string, unknown>>,
	projects: readonly LocalNetworkProjectSample[] = [],
): boolean {
	const remoteProjects = new Set(
		projects
			.filter((project) => project.kind === "ssh")
			.map((project) => project.id),
	);
	if (agents.some((agent) => isLocalAgent(agent, remoteProjects))) {
		return true;
	}
	for (const layout of Object.values(layouts)) {
		for (const panel of panelsFromLayout(layout)) {
			if (isLocalTerminalPanel(panel.component, panel.params)) {
				return true;
			}
		}
	}
	return false;
}

export const LOCAL_NETWORK_PROBE_INTERVAL_MS = 3_000;
export const LOCAL_NETWORK_PROBE_MAX_MS = 30_000;
export const LOCAL_NETWORK_PROBE_REQUIRED_PASSES = 2;

const STARTER_BUILD_UUID_RE =
	/^[\dA-F]{8}-[\dA-F]{4}-[\dA-F]{4}-[\dA-F]{4}-[\dA-F]{12}$/;

/** Normalizes a persisted starter build UUID, dropping malformed values. */
export function normalizeStarterBuildUuid(value: unknown): string | undefined {
	if (typeof value !== "string") return undefined;
	const normalized = value.trim().toUpperCase();
	return STARTER_BUILD_UUID_RE.test(normalized) ? normalized : undefined;
}

export type LocalNetworkNoticeMode = "first" | "reshown" | "hidden";

/** Decides whether the macOS Local Network notice should show for the first
 * time, show once more after a starter build change, or stay hidden (#4060).
 * An earlier answer without a recorded build counts for the previous starter. */
export function localNetworkNoticeMode(params: {
	readonly answered: boolean;
	readonly answeredStarterBuild?: string;
	readonly currentStarterBuild?: string | null;
}): LocalNetworkNoticeMode {
	if (!params.answered) return "first";
	const current = normalizeStarterBuildUuid(params.currentStarterBuild);
	if (!current) return "hidden";
	const recorded = normalizeStarterBuildUuid(params.answeredStarterBuild);
	return recorded === current ? "hidden" : "reshown";
}

export type LocalNetworkProbeOutcome =
	| {
			readonly outcome: "allowed" | "blocked" | "cancelled";
			readonly attempts: number;
			readonly starterBuild: string | null;
	  }
	| {
			readonly outcome: "not_under_starter";
			readonly attempts: number;
			readonly starterBuild: null;
	  }
	| {
			readonly outcome: "error";
			readonly attempts: number;
			readonly starterBuild: string | null;
			readonly error: unknown;
	  };

function abortableSleep(ms: number, signal?: AbortSignal): Promise<void> {
	if (signal?.aborted) return Promise.resolve();
	return new Promise((resolve) => {
		const onAbort = () => {
			clearTimeout(timer);
			resolve();
		};
		const timer = setTimeout(() => {
			signal?.removeEventListener("abort", onAbort);
			resolve();
		}, ms);
		signal?.addEventListener("abort", onAbort, { once: true });
	});
}

/** Sends one local-network packet every `intervalMs` (3 s) until
 * `requiredPasses` (2) consecutive packets get through, for at most
 * `maxDurationMs` (30 s). Stops early if the backend is not under the starter,
 * the first request fails, or `signal` aborts (#4060). */
export async function probeLocalNetworkUntilAllowed(options: {
	readonly requestOnce: () => Promise<MacosLocalNetworkRequestResult>;
	readonly intervalMs?: number;
	readonly maxDurationMs?: number;
	readonly requiredPasses?: number;
	readonly now?: () => number;
	readonly sleep?: (ms: number, signal?: AbortSignal) => Promise<void>;
	readonly signal?: AbortSignal;
}): Promise<LocalNetworkProbeOutcome> {
	const intervalMs = options.intervalMs ?? LOCAL_NETWORK_PROBE_INTERVAL_MS;
	const maxDurationMs = options.maxDurationMs ?? LOCAL_NETWORK_PROBE_MAX_MS;
	const requiredPasses =
		options.requiredPasses ?? LOCAL_NETWORK_PROBE_REQUIRED_PASSES;
	const now = options.now ?? (() => Date.now());
	const sleep = options.sleep ?? abortableSleep;
	const signal = options.signal;

	const startedAt = now();
	let attempts = 0;
	let consecutiveAllowed = 0;
	let lastStarterBuild: string | null = null;
	let lastError: unknown = null;
	let sawErrorLast = false;

	while (true) {
		if (signal?.aborted) {
			return {
				outcome: "cancelled",
				attempts,
				starterBuild: lastStarterBuild,
			};
		}
		try {
			const result = await options.requestOnce();
			attempts += 1;
			if (signal?.aborted) {
				return {
					outcome: "cancelled",
					attempts,
					starterBuild: lastStarterBuild,
				};
			}
			sawErrorLast = false;
			if (!result.underStarter) {
				return {
					outcome: "not_under_starter",
					attempts,
					starterBuild: null,
				};
			}
			const build = normalizeStarterBuildUuid(result.starterBuild);
			if (build) lastStarterBuild = build;
			if (result.sent) {
				consecutiveAllowed += 1;
				if (consecutiveAllowed >= requiredPasses) {
					return {
						outcome: "allowed",
						attempts,
						starterBuild: lastStarterBuild,
					};
				}
			} else {
				consecutiveAllowed = 0;
			}
		} catch (error) {
			attempts += 1;
			if (signal?.aborted) {
				return {
					outcome: "cancelled",
					attempts,
					starterBuild: lastStarterBuild,
				};
			}
			consecutiveAllowed = 0;
			lastError = error;
			sawErrorLast = true;
			if (attempts === 1) {
				return {
					outcome: "error",
					attempts,
					starterBuild: lastStarterBuild,
					error,
				};
			}
		}

		if (signal?.aborted) {
			return {
				outcome: "cancelled",
				attempts,
				starterBuild: lastStarterBuild,
			};
		}
		const elapsed = now() - startedAt;
		if (elapsed + intervalMs > maxDurationMs) {
			if (sawErrorLast) {
				return {
					outcome: "error",
					attempts,
					starterBuild: lastStarterBuild,
					error: lastError,
				};
			}
			return {
				outcome: "blocked",
				attempts,
				starterBuild: lastStarterBuild,
			};
		}
		await sleep(intervalMs, signal);
	}
}

export type SettingsLocalNetworkOutcome =
	| "starter"
	| "app_fallback"
	| "cancelled";

/** Triggers a macOS Local Network prompt from Settings: runs the 3 s-until-2
 * backend probe loop (up to 30 s) when the local backend runs under Dure's
 * session starter, and falls back to the desktop app's own
 * `request_privacy_prompt("local_network")` otherwise. */
export async function requestSettingsLocalNetwork(deps: {
	readonly requestViaBackend: () => Promise<MacosLocalNetworkRequestResult>;
	readonly requestViaApp: () => Promise<void>;
	readonly onStarterRequested?: (starterBuild: string | null) => void;
	readonly intervalMs?: number;
	readonly maxDurationMs?: number;
	readonly requiredPasses?: number;
	readonly now?: () => number;
	readonly sleep?: (ms: number, signal?: AbortSignal) => Promise<void>;
	readonly signal?: AbortSignal;
}): Promise<SettingsLocalNetworkOutcome> {
	const result = await probeLocalNetworkUntilAllowed({
		requestOnce: deps.requestViaBackend,
		intervalMs: deps.intervalMs,
		maxDurationMs: deps.maxDurationMs,
		requiredPasses: deps.requiredPasses,
		now: deps.now,
		sleep: deps.sleep,
		signal: deps.signal,
	});
	if (result.outcome === "cancelled" || deps.signal?.aborted) {
		return "cancelled";
	}
	// Once attempt 1 confirmed the backend runs under the starter (attempts > 1),
	// a later transient error must not fall back to sending an app-side packet.
	if (
		result.outcome === "allowed" ||
		result.outcome === "blocked" ||
		(result.outcome === "error" && result.attempts > 1)
	) {
		deps.onStarterRequested?.(result.starterBuild);
		return "starter";
	}
	if (deps.signal?.aborted) {
		return "cancelled";
	}
	// Older, unreachable, or non-starter backend: fall back to the app's own prompt.
	await deps.requestViaApp();
	return "app_fallback";
}
