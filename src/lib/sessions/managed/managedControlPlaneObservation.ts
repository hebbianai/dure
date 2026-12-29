// The control-plane observation the managed session services share.
//
// The reboot recovery and shell services each ran the same observation every
// five seconds (an exact session batch, every window's isVisible/isMinimized
// and session metadata writes to the store), which doubled IPC and store
// churn. A short TTL cache and one fetch in flight let the periodic passes
// share one observation.
//
// A re-check at a destructive boundary (reboot recovery's fresh observation,
// the shell's promote re-check) passes maxAgeMs: 0, which never reuses the
// cache or a fetch in flight: the boundary is recomputed from a fresh exact
// lookup sampled after the check, and a cache must not weaken that.

import { getAllWebviewWindows } from "@tauri-apps/api/webviewWindow";
import { isRuntimeStateInBindingGeneration } from "@/lib/agents/agentRuntimeLiveness";
import {
	exactHmuxSessionTargetKey,
	foundExactHmuxSessions,
	inspectHmuxSessionsExact,
} from "@/lib/hmux/identity/exactHmuxSessionInspection";
import { isHmuxProviderSessionSourceBinding } from "@/lib/hmux/identity/hmuxProviderSessionSource";
import type {
	HmuxExactSessionInspectionResult,
	HmuxExactSessionTarget,
	HmuxSessionSummary,
} from "@/lib/ipc";
import {
	createSampledSessionAgentRuntimeObservations,
	type SessionAgentRuntimeSample,
} from "@/lib/sessions/runtime/sampledSessionAgentRuntimeObservations";
import { isTerminalPaneBindingV1 } from "@/lib/terminal/terminalBinding";
import {
	assessDesktopVisibilityLeases,
	isDesktopWorkspaceWindowLabel,
	syncDesktopVisibilityLeasesFromNative,
} from "@/lib/workspace/desktop/desktopVisibilityLease";
import { panelsFromLayout } from "@/lib/workspace/layout/layoutLifecycle";
import { useStore } from "@/store";
import type { AgentRuntimeBindingV1 } from "@/types";

type ManagedAgentBinding = Extract<
	AgentRuntimeBindingV1,
	{ runtime: "hmux_managed_v1" }
>;

export interface ManagedControlPlaneObservation {
	sessions: HmuxSessionSummary[];
	visibleDesktopIds: ReadonlySet<string>;
}

/** 두 서비스의 5초 틱이 같은 창에서 겹칠 때만 공유되도록 주기의 절반 이하. */
export const MANAGED_OBSERVATION_SHARE_MS = 2_500;

/** How long a pass vouches for the Agents' Host states it found. A pass runs
 * every 5 s, but the maintenance lane may hold one up to 60 s behind
 * interaction; the observation outlives that, then lapses. */
export const MANAGED_OBSERVATION_FRESHNESS_MS = 90_000;

const agentRuntimeObservations = createSampledSessionAgentRuntimeObservations({
	begin: (sessionId) =>
		useStore.getState().beginSessionAgentRuntimeObservation(sessionId),
	freshnessMs: MANAGED_OBSERVATION_FRESHNESS_MS,
});

/** The Host runtime states an inspection carries, split by what the pass can
 * vouch for. A state in a registered Agent's binding generation is observed,
 * the rule the Agent's semantic stream follows, so a reconnecting stream does
 * not leave a live Agent reading Status unavailable (#819). Every other state
 * only converges. */
function inspectedRuntimeStates(
	results: readonly HmuxExactSessionInspectionResult[],
	agentBindings: ReadonlyMap<string, ManagedAgentBinding>,
): {
	observed: SessionAgentRuntimeSample[];
	converged: SessionAgentRuntimeSample[];
} {
	const observed: SessionAgentRuntimeSample[] = [];
	const converged: SessionAgentRuntimeSample[] = [];
	for (const result of results) {
		if (result.outcome !== "found" || !result.agentRuntimeState) continue;
		const sample = {
			sessionId: result.session.sessionId,
			state: result.agentRuntimeState,
		};
		const binding = agentBindings.get(exactHmuxSessionTargetKey(result.session));
		const vouched =
			binding !== undefined &&
			isRuntimeStateInBindingGeneration(binding, sample.state);
		(vouched ? observed : converged).push(sample);
	}
	return { observed, converged };
}

async function fetchObservation() {
	const state = useStore.getState();
	const targets = new Map<string, HmuxExactSessionTarget>();
	const agentBindings = new Map<string, ManagedAgentBinding>();
	for (const agent of state.agents) {
		const binding = agent.runtimeBinding;
		if (binding?.runtime !== "hmux_managed_v1" || binding.source !== "local") {
			continue;
		}
		const target = {
			sessionId: binding.sessionId,
			workspaceId: binding.workspaceId,
		};
		const key = exactHmuxSessionTargetKey(target);
		targets.set(key, target);
		agentBindings.set(key, binding);
	}
	for (const layout of Object.values(state.layouts)) {
		for (const panel of panelsFromLayout(layout)) {
			if (panel.component !== "terminal") continue;
			const binding = isTerminalPaneBindingV1(panel.params.binding)
				? panel.params.binding
				: undefined;
			if (binding?.source !== "local") {
				continue;
			}
			const localShell = isHmuxProviderSessionSourceBinding(binding, panel.component);
			if (!localShell) continue;
			const target = {
				sessionId: binding.sessionId,
				workspaceId: binding.workspaceId,
			};
			targets.set(exactHmuxSessionTargetKey(target), target);
		}
	}
	const [inspectionResults, windows] = await Promise.all([
		inspectHmuxSessionsExact([...targets.values()]),
		getAllWebviewWindows(),
	]);
	const sessions = foundExactHmuxSessions(inspectionResults);
	// The Host's authoritative runtime state rides on the same inspection.
	// Streamed frames are the fast path; this is the convergence path for a
	// window that missed one (a pane read as waiting through a whole turn,
	// 2026-09-14, #840). The store's revision fence keeps a stale probe from
	// moving anything backwards.
	const runtimeStates = inspectedRuntimeStates(inspectionResults, agentBindings);
	const workspaceWindows = windows.filter((window) =>
		isDesktopWorkspaceWindowLabel(window.label),
	);
	const [nativeVisibility] = await Promise.all([
		Promise.all(
			workspaceWindows.map(async (window) => ({
				label: window.label,
				visible: (await window.isVisible()) && !(await window.isMinimized()),
			})),
		),
		syncDesktopVisibilityLeasesFromNative(),
	]);
	const visibility = assessDesktopVisibilityLeases(
		windows.map((window) => window.label),
		Date.now(),
		new Set(
			nativeVisibility
				.filter((window) => window.visible)
				.map((window) => window.label),
		),
	);
	return { sessions, runtimeStates, visibility };
}

let cached:
	| { atMs: number; value: ManagedControlPlaneObservation | undefined }
	| undefined;
let inFlight: Promise<ManagedControlPlaneObservation | undefined> | undefined;

export async function observeManagedControlPlane(options: {
	maxAgeMs: number;
}): Promise<ManagedControlPlaneObservation | undefined> {
	if (document.visibilityState === "hidden") return undefined;
	const now = Date.now();
	if (options.maxAgeMs > 0 && cached && now - cached.atMs <= options.maxAgeMs) {
		return cached.value;
	}
	// 주기 패스는 진행 중 fetch에 합류하고, 경계(0)는 항상 새로 시작한다 —
	// 검사 완료 이전에 시작된 관측이 경계 재검증의 근거가 되면 안 된다.
	if (options.maxAgeMs > 0 && inFlight) return inFlight;
	const settle = (
		result: Awaited<ReturnType<typeof fetchObservation>> | undefined,
	): ManagedControlPlaneObservation | undefined => {
		const value = result?.visibility.complete
			? {
					sessions: result.sessions,
					visibleDesktopIds: result.visibility.visibleDesktopIds,
				}
			: undefined;
		// A newer request retires shared publication, not this caller's result.
		if (inFlight === fetch) {
			// Store subscribers can reenter synchronously: advance the cache first.
			cached = { atMs: Date.now(), value };
			// Publish the complete metadata batch even if visibility is incomplete.
			if (result) {
				const store = useStore.getState();
				store.setHmuxSessionsMetadata(result.sessions);
				agentRuntimeObservations.publishPass(result.runtimeStates.observed);
				for (const { sessionId, state } of result.runtimeStates.converged) {
					store.setSessionAgentRuntimeState(sessionId, state);
				}
			}
		}
		return value;
	};
	const fetch = fetchObservation()
		.then(settle)
		.catch((error) => {
			console.warn("[managed exact observation]", error);
			return settle(undefined);
		})
		.finally(() => {
			if (inFlight === fetch) inFlight = undefined;
		});
	inFlight = fetch;
	return fetch;
}

/** 테스트 전용 — 모듈 전역 캐시·비행 상태 격리. */
export function resetManagedControlPlaneObservationForTest(): void {
	cached = undefined;
	inFlight = undefined;
	agentRuntimeObservations.releaseAll();
}
