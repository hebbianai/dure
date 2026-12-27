import { useMemo, useState } from "react";
import { usePaneAgentUpdate } from "@/components/agents/useAgentUpdate";
import {
	useAgentSessionPaneMirror,
	useAgentSessionPanePublication,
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

/** The pane and Work both hand the local offer to this window's one run. */
export function usePaneRehost(
	agent: Agent,
	paneId: string | undefined,
): AgentRehostSurface | undefined {
	const agentId =
		paneId && nativeConversationViewAvailability(agent, undefined).offered
			? managedAgentBuildRehostSource(agent)
			: undefined;
	const refreshing = usePaneActionPending(paneId, "rehost");
	const { offer, held, refused, stoppedAt } = usePaneAgentUpdate(agentId);
	if (!agentId) return undefined;
	const row = held ?? refused;
	return {
		presentation: {
			version: offer?.toVersion ?? null,
			rowText: row ? agentPaneRowText(row, row.state, stoppedAt) : null,
			refused: !!refused,
			refreshing,
		},
		run: async () => {
			if (offer && !refreshing) addAgentUpdate(offer, agentUpdateBackend);
		},
	};
}

/** Publish for the pane's lifetime, even while it only shows a status card. */
export function useAgentSessionRehostPublication(agent: Agent, paneId: string) {
	const surface = usePaneRehost(agent, paneId);
	useAgentSessionPanePublication(paneId, surface, agentSessionRehost.publish);
	return surface;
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
	const presentation = useAgentSessionPaneMirror(mirror);
	const [undelivered, setUndelivered] =
		useState<AgentRehostSurface["presentation"]>();
	// An older source ignores this channel. Keep the quiet reason until a
	// source answers, including an explicit null when its pane is gone.
	if (mirror && presentation === undefined) return undefined;
	if (!mirror || !presentation || presentation === undelivered) {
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
				setUndelivered(presentation);
			}
		},
	};
}
