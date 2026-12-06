import { hmuxManagedAgentSemanticObserverClient } from "@/lib/agents/managedAgentSemanticObserverClient";
import { hmux } from "@/lib/ipc";
import { attachStructuredTerminalRecords } from "@/lib/terminal/structuredTerminalRecordAdapter";
import { hmuxManagedBinding } from "@/lib/terminal/terminalBinding";
import type { WorkspacePerformanceFixtureSession } from "./fixture";
import observerEnergyPlan from "./observerEnergyPlan.json";

/** How the main window follows every managed agent in one measured window.
 * `semantic` is the product's background observer. `read_only` replays what
 * it did before #1242: the full terminal stream, every frame read and then
 * dropped. `none` is the baseline with no observers. */
export type ObserverEnergyMode = "none" | "read_only" | "semantic";

export interface WorkspaceObserverEnergyEvidence {
	workload: "managed-shell-spinning-fake-tui";
	observers: number;
	windowMs: number;
	windows: Array<{ ordinal: number; mode: ObserverEnergyMode }>;
}

type Close = () => Promise<void>;
type Binding = ReturnType<typeof hmuxManagedBinding>;

const follow: Record<
	Exclude<ObserverEnergyMode, "none">,
	(binding: Binding) => Promise<Close>
> = {
	semantic: async (binding) => {
		const connection = await hmuxManagedAgentSemanticObserverClient.connect({
			binding,
			sshHosts: [],
			onRuntimeState: () => undefined,
			onConversationIdentity: () => undefined,
			onDisconnected: () => undefined,
		});
		return () => connection.close();
	},
	read_only: async (binding) => {
		const observerId = `qa-observer-energy-${crypto.randomUUID()}`;
		const abort = new AbortController();
		const attachment = await attachStructuredTerminalRecords({
			observerId,
			surfaceId: `${observerId}-surface`,
			access: "read_only",
			binding,
			sshHosts: [],
			signal: abort.signal,
			isCurrent: () => !abort.signal.aborted,
		});
		attachment.startDelivery();
		void (async () => {
			while (!abort.signal.aborted) await attachment.readRecord();
		})().catch(() => undefined);
		return async () => {
			abort.abort();
			await hmux.detachStructuredTerminal(observerId);
		};
	},
};

export function observerEnergyModes(): readonly ObserverEnergyMode[] {
	const modes = observerEnergyPlan.modes as ObserverEnergyMode[];
	if (
		modes.length === 0 ||
		modes.some((mode) => mode !== "none" && !(mode in follow))
	) {
		throw new Error("observer energy plan names an unknown mode");
	}
	return modes;
}

const pause = (ms: number) =>
	new Promise<void>((resolve) => setTimeout(resolve, ms));

/** Publishes `observer_energy:<ordinal>:<mode>:start|end` around each window
 * so the native client can bracket it with process counters. */
export async function runWorkspaceObserverEnergy(
	sessions: readonly WorkspacePerformanceFixtureSession[],
) {
	const status = window.__DURE_WORKSPACE_PERFORMANCE_QA__;
	if (!status) throw new Error("observer energy QA status missing");
	const bindings = sessions.map(({ session }) =>
		hmuxManagedBinding(
			session.sessionId,
			session.workspaceId,
			undefined,
			undefined,
			session.stopFence,
		),
	);
	const evidence: WorkspaceObserverEnergyEvidence = {
		workload: "managed-shell-spinning-fake-tui",
		observers: bindings.length,
		windowMs: observerEnergyPlan.windowMs,
		windows: [],
	};
	status.observerEnergy = evidence;
	for (const [ordinal, mode] of observerEnergyModes().entries()) {
		status.phase = `observer_energy_attach:${ordinal}:${mode}`;
		const closers =
			mode === "none"
				? []
				: await Promise.all(bindings.map((binding) => follow[mode](binding)));
		try {
			await pause(observerEnergyPlan.settleMs);
			status.phase = `observer_energy:${ordinal}:${mode}:start`;
			await pause(observerEnergyPlan.windowMs);
			status.phase = `observer_energy:${ordinal}:${mode}:end`;
			await pause(observerEnergyPlan.edgeHoldMs);
			evidence.windows.push({ ordinal, mode });
		} finally {
			await Promise.all(closers.map((close) => close()));
		}
	}
}
