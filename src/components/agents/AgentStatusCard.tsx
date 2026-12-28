import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { Expand } from "lucide-react";
import type { ReactNode } from "react";
import { AgentRow } from "@/components/agents/AgentRow";
import {
	type AgentRowPlacement,
	useAgentRowFacts,
} from "@/components/agents/useAgentRowFacts";
import { useFinishAgentRestart } from "@/components/agents/useFinishAgentRestart";
import { useAgentUpdatingLine } from "@/components/agents/useAgentUpdate";
import { useAgentAttentionPlacement } from "@/components/agents/useNextUp";
import { StatusCardMessage } from "@/components/common/StatusCardMessage";
import { Button } from "@/components/ui/button";
import { useAgentLargeViewSource } from "@/components/workspace/AgentLargeViewSourceProxy";
import { usePaneActionPending } from "@/components/workspace/useNamedPaneAction";
import { useWorkspaceRuntimeDesktopId } from "@/components/workspace/WorkspaceRuntimeContext";
import { agentRowModel } from "@/lib/agents/agentRowModel";
import { t } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";
import { openAgentSessionWindow } from "@/lib/workspace/window/windows";
import type { Agent } from "@/types";

/** Where the card's agent stands. A card stands in for its pane, so it
 * reports the agent exactly as Next up does: why a person is needed, or a
 * result nobody has looked at yet (focusing the pane clears it). Otherwise
 * it shows the agent's display state alone. */
function useStatusCardPlacement(agent: Agent, restarting: boolean): AgentRowPlacement {
	const { state, ...placement } = useAgentAttentionPlacement(agent.id);
	return {
		...placement,
		...(restarting && state === "exited" ? {} : { state }),
		...(agent.branch ? { branch: agent.branch } : {}),
	};
}

/** Buttons without a surface line up by their labels: they reach out of the
 * card's inset by their own padding, where it has one. */
const REACH_OUT = "-mx-2 @max-[150px]:mx-0";

/** What an agent pane too small to read shows instead of its terminal or
 * conversation: the agent's row, a way to its large window, and how to get
 * the live view back. Below the row it says one thing: while the agent's
 * session is gone or unreachable, `message` says so in place of the usual
 * line. The pane keeps its runtime, hooks and recovery; only the live
 * presentation is gone, so nothing here reads transcripts, leases a
 * conversation or runs a timer. `children` are the pane's own hidden
 * controls (the pane menu's history and delegate entries open them). */
export function AgentStatusCard({
	agent,
	paneId,
	view,
	message,
	children,
}: {
	agent: Agent;
	paneId: string;
	/** What making the pane larger brings back. */
	view: "terminal" | "conversation";
	/** What the card says about the agent's session, or `usual` while there is
	 * nothing to say. */
	message?: (usual: ReactNode) => ReactNode;
	children?: ReactNode;
}) {
	const restart = useFinishAgentRestart(agent, paneId);
	const facts = useAgentRowFacts(agent.id, useStatusCardPlacement(agent, !!restart));
	const desktopId = useWorkspaceRuntimeDesktopId();
	const largeView = useAgentLargeViewSource(
		{ agentId: agent.id, sourceWindowLabel: getCurrentWebviewWindow().label },
		paneId,
	);
	const openLargeWindow = agentSessionWindowTarget(agent)
		? () =>
				void openAgentSessionWindow(
					agent.id,
					facts?.title,
					desktopId ? `${desktopId}:${paneId}` : undefined,
				)
		: undefined;
	const rehosting = usePaneActionPending(paneId, "rehost");
	const updating = useAgentUpdatingLine(agent.id, paneId, restart?.text);
	const replacing = rehosting || updating !== null;
	const usual = (
		<div className={cn("flex flex-col items-start gap-1", REACH_OUT)}>
			{openLargeWindow && (
				<Button variant="ghost" size="xs" wrap onClick={openLargeWindow}>
					<Expand />
					{largeView
						? t("terminal.largeView.bringToFront")
						: t("terminal.largeView.open")}
				</Button>
			)}
			<p className="px-2 text-meta leading-4 text-muted-foreground">
				{view === "terminal"
					? t("workspace.statusCard.enlargeForTerminal")
					: t("workspace.statusCard.enlargeForConversation")}
			</p>
		</div>
	);
	return (
		<div
			data-slot="agent-status-card"
			className="@container flex h-full min-h-0 flex-col gap-2 overflow-y-auto p-2"
		>
			{facts && (
				<AgentRow
					row={agentRowModel(facts)}
					variant="card"
					onSelect={openLargeWindow}
				/>
			)}
			{/* In line with the inside of the row. The narrowest cards give that
			 * room to the words, so fewer of them break. */}
			<div className="flex flex-col gap-2 px-3 @max-[150px]:px-0">
				{replacing && (
					<StatusCardMessage
						text={updating ?? t("workspace.rehost.progress")}
						actions={restart?.action && (
							<Button
								type="button"
								size="xs"
								variant="outline"
								wrap
								disabled={restart.busy}
								onClick={restart.finish}
							>
								{restart.action}
							</Button>
						)}
					/>
				)}
				{/* Kept while it is refreshed: the message says why when that fails. */}
				<div hidden={replacing}>{message ? message(usual) : usual}</div>
				{children && (
					<div
						className={cn(
							"flex flex-wrap items-center gap-1 empty:hidden",
							REACH_OUT,
						)}
					>
						{children}
					</div>
				)}
			</div>
		</div>
	);
}
