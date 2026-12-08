import { hmuxManagedAgentSemanticObserverClient } from "@/lib/agents/managedAgentSemanticObserverClient";
import { hmux } from "@/lib/ipc";
import { attachStructuredTerminalRecords } from "@/lib/terminal/structuredTerminalRecordAdapter";
import { hmuxManagedBinding } from "@/lib/terminal/terminalBinding";
import { runEnergyWindows } from "./energyWindows";
import type { WorkspacePerformanceFixtureSession } from "./fixture";

type Close = () => Promise<void>;
type Binding = ReturnType<typeof hmuxManagedBinding>;

async function followSemantic(binding: Binding): Promise<Close> {
	const connection = await hmuxManagedAgentSemanticObserverClient.connect({
		binding,
		sshHosts: [],
		onRuntimeState: () => undefined,
		onConversationIdentity: () => undefined,
		onDisconnected: () => undefined,
	});
	return () => connection.close();
}

async function followReadOnly(binding: Binding): Promise<Close> {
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
}

/** How the main window follows every managed agent in one measured window.
 * `semantic` is the product's background observer. `read_only` replays what
 * it did before #1242: the full terminal stream, every frame read and then
 * dropped. `none` is the baseline with no observers. */
export function runWorkspaceObserverEnergy(
	sessions: readonly WorkspacePerformanceFixtureSession[],
) {
	const bindings = sessions.map(({ session }) =>
		hmuxManagedBinding(
			session.sessionId,
			session.workspaceId,
			undefined,
			undefined,
			session.stopFence,
		),
	);
	const following = (follow: (binding: Binding) => Promise<Close>) => async () => {
		const closers = await Promise.all(bindings.map(follow));
		return {
			close: async () => {
				await Promise.all(closers.map((close) => close()));
			},
		};
	};
	return runEnergyWindows("observers", bindings.length, {
		none: async () => ({ close: async () => undefined }),
		read_only: following(followReadOnly),
		semantic: following(followSemantic),
	});
}
