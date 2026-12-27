import { useMemo, useState } from "react";
import { usePaneAgentUpdate } from "@/components/agents/useAgentUpdate";
import {
	useAgentSessionPanePublication,
	useAgentSessionPaneSnapshot,
} from "@/components/workspace/useAgentSessionPaneChannel";
import { usePaneActionPending } from "@/components/workspace/useNamedPaneAction";
import { agentUpdateBackend } from "@/lib/agents/agentUpdateBackend";
import { addAgentUpdate } from "@/lib/agents/agentUpdateRun";
import { agentPaneRowText } from "@/lib/agents/agentUpdateText";
import { nativeConversationViewAvailability } from "@/lib/agents/nativeConversationView";
import { t } from "@/lib/i18n";
import { managedAgentBuildRehostSource } from "@/lib/sessions/managed/managedBuildRehostAuthority";
import { agentSessionWindowRehost } from "@/lib/workspace/window/agentSessionWindowPaneMirrors";
import {
	type AgentRehostSurface,
	agentSessionRehost,
} from "@/lib/workspace/window/agentSessionWindowRehost";
import type { AgentSessionSource } from "@/lib/workspace/window/agentSessionWindowSource";
import type { Agent } from "@/types";

/** Every press hands the local offer to this window's one run. Only the
 * pane and Work have a Refresh action to name beside a waiting row. */
export function usePaneRehost(
	agent: Agent,
	paneId: string | undefined,
	surface: "pane" | "large_window" = "pane",
): AgentRehostSurface | undefined {
	const agentId =
		paneId && nativeConversationViewAvailability(agent, undefined).offered
			? managedAgentBuildRehostSource(agent)
			: undefined;
	const refreshing = usePaneActionPending(paneId, "rehost");
	const { offer, held, refused, stoppedAt } = usePaneAgentUpdate(agentId);
	if (!agentId) return undefined;
	const row = held ?? refused;
	if (surface === "large_window" && !row && !offer) return undefined;
	return {
		presentation: {
			version: offer?.toVersion ?? null,
			rowText: row ? agentPaneRowText(row, row.state, stoppedAt, surface) : null,
			refused: !!refused,
			refreshing,
		},
		run: async () => {
			if (offer && !refreshing) addAgentUpdate(offer, agentUpdateBackend);
		},
	};
}

/** The run belongs to this window, even when the Space is out of cache.
 * The pane ID only identifies a Refresh that may be in progress. */
export function AgentSessionRehostPublication({
	agent,
	paneId,
}: { agent: Agent; paneId: string }) {
	const surface = usePaneRehost(agent, paneId, "large_window");
	useAgentSessionPanePublication(agent.id, surface, agentSessionRehost.publish);
	return null;
}

export function useAgentSessionWindowRehost(
	agentId: string,
	{ windowLabel, paneOwnerId }: AgentSessionSource,
): AgentRehostSurface | undefined {
	const mirror = useMemo(
		() =>
			agentSessionWindowRehost({
				agentId,
				sourceWindowLabel: windowLabel,
				sourcePaneOwnerId: paneOwnerId,
			}),
		[agentId, windowLabel, paneOwnerId],
	);
	const snapshot = useAgentSessionPaneSnapshot(mirror);
	const presentation = snapshot?.presentation;
	const [undelivered, setUndelivered] = useState<typeof snapshot>();
	// No source, a silent older window and a window with nothing to offer
	// all leave the composer's quiet reason alone.
	if (!mirror || (!presentation?.version && !presentation?.rowText))
		return undefined;
	if (snapshot === undelivered) {
		return {
			presentation: {
				version: null,
				rowText: t("workspace.agentWindow.sourcePaneMissing"),
				refused: true,
				refreshing: false,
			},
			run: async () => {},
		};
	}
	return {
		presentation,
		run: async (command) => {
			try {
				await mirror.run(command);
			} catch {
				// A late failure cannot replace a newer row or a new source.
				setUndelivered(snapshot);
				// Unchanged offers are not broadcast again. Ask once, without
				// retrying an update whose delivery is uncertain.
				mirror.rewatch();
			}
		},
	};
}
