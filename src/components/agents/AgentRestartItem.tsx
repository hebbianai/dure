import { CircleArrowUp, RotateCw, Undo2 } from "lucide-react";
import {
	type ComponentType,
	type ReactNode,
	useSyncExternalStore,
} from "react";
import { useAgentRestart } from "@/components/agents/useAgentUpdate";
import { useFinishAgentRestart } from "@/components/agents/useFinishAgentRestart";
import { usePaneActionPending } from "@/components/workspace/useNamedPaneAction";
import { agentRestartEntries } from "@/lib/agents/agentRestartMenu";
import {
	clearRestartToast,
	sayRestartAsked,
} from "@/lib/agents/agentRestartToast";
import { agentRuntimePaneActionOwnerKey } from "@/lib/agents/agentRuntimePaneAction";
import type { AgentUpdateCandidate } from "@/lib/agents/agentUpdate";
import { agentUpdateBackend } from "@/lib/agents/agentUpdateBackend";
import {
	addAgentUpdate,
	agentUpdateRowInHand,
	cancelAgentRestart,
	getAgentUpdateRun,
} from "@/lib/agents/agentUpdateRun";
import { agentPaneRowText } from "@/lib/agents/agentUpdateText";
import { t } from "@/lib/i18n";
import { showToast } from "@/lib/toast";
import {
	paneActionPending,
	paneRestart,
	subscribePaneRestarts,
} from "@/lib/workspace/pane/paneActionRegistry";
import type { Agent } from "@/types";

/** Hands the agent to the run, which reads its state again on admission. */
function restartAgent(candidate: AgentUpdateCandidate, paneId?: string): void {
	const handed = addAgentUpdate(candidate, agentUpdateBackend);
	const { rows, stoppedAt } = getAgentUpdateRun();
	const stopped = rows.find((row) => row.agentId === stoppedAt);
	if (candidate.restart) sayRestartAsked(candidate, handed, stopped?.name);
	else
		showToast(
			handed.kind === "waiting"
				? agentPaneRowText(candidate, handed)
				: t("agents.update.betweenTurns"),
			paneId ? { paneId } : undefined,
		);
}

/** Mounted only while the pane, toolbar or Work menu is open. */
export function AgentRestartItem({
	agent,
	Item,
	paneId,
	defer,
}: {
	agent: Agent;
	Item: ComponentType<{
		onSelect: () => void;
		disabled?: boolean;
		children: ReactNode;
	}>;
	paneId?: string;
	defer?: (action: () => void) => void;
}) {
	const { restart, offer, held, state, runtime, readLatest } =
		useAgentRestart(agent);
	const key = agentRuntimePaneActionOwnerKey(agent);
	const pane = useSyncExternalStore(subscribePaneRestarts, () =>
		paneRestart(key, paneId),
	);
	const target = paneId ?? pane?.paneId;
	const finish = useFinishAgentRestart(agent, target);
	const busy = usePaneActionPending(target, "rehost");
	const entries = agentRestartEntries({
		state,
		runtime,
		held,
		finish,
		busy,
		run: !!restart,
		version:
			offer?.toVersion ?? (held && !held.restart ? held.toVersion : undefined),
		immediate: pane?.restart?.immediate,
		missingId: pane?.restart?.missingId,
	});

	function cancel() {
		cancelAgentRestart(agent.id);
		clearRestartToast(agent.id);
	}

	function immediate(override = false) {
		// Focus restoration can outlive this menu. Read the committed handler
		// and the current turn again, never a successor pane or conversation.
		const currentPane = paneRestart(key, target);
		const action = currentPane?.restart;
		const row = agentUpdateRowInHand(agent.id);
		if (
			!action ||
			currentPane.owner !== pane?.owner ||
			action.missingId ||
			!target ||
			paneActionPending(target, "rehost") ||
			row?.state.kind === "updating" ||
			row?.state.kind === "checking"
		)
			return;
		if (!override) {
			const [current] = agentRestartEntries({
				...readLatest(),
				immediate: action.immediate,
				held: row,
			});
			if (!current || current.override || row) return;
		}
		if (row?.restart) cancel();
		action.run();
	}

	return entries.map(({ way, label, detail, disabled, override }) => {
		const onSelect = () => {
			switch (way) {
				case "finish":
					return void finish?.finish();
				case "cancel":
					return cancel();
				case "run":
					return restart && restartAgent(restart, target);
				case "update":
					return offer && restartAgent(offer, target);
				case "refresh":
					if (defer) return defer(() => immediate(override));
					break;
			}
			immediate(override);
		};
		return (
			<Item
				key={override ? "now" : way}
				onSelect={onSelect}
				disabled={disabled}
			>
				{way === "cancel" ? (
					<Undo2 />
				) : way === "update" ? (
					<CircleArrowUp />
				) : (
					<RotateCw />
				)}
				<span className="min-w-0 flex-1 whitespace-normal text-xs">
					<span className="block">{label}</span>
					{detail && (
						<span className="block text-[10px] leading-tight text-muted-foreground">
							{detail}
						</span>
					)}
				</span>
			</Item>
		);
	});
}
