import { useMemo, useState } from "react";
import { usePaneAgentUpdate } from "@/components/agents/useAgentUpdate";
import {
	useAgentSessionPaneMirror,
	useAgentSessionPanePublication,
} from "@/components/workspace/useAgentSessionPaneChannel";
import { usePaneActionPending } from "@/components/workspace/useNamedPaneAction";
import {
	buildNativeAgentRehostPresentation,
	type NativeAgentRehostSurface,
} from "@/lib/agents/agentRehostSurface";
import { agentUpdateBackend } from "@/lib/agents/agentUpdateBackend";
import { addAgentUpdate } from "@/lib/agents/agentUpdateRun";
import { managedAgentBuildRehostSource } from "@/lib/sessions/managed/managedBuildRehostAuthority";
import type { AgentSessionWindowRoute } from "@/lib/workspace/window/agentSessionWindowCommand";
import { agentSessionWindowRehost } from "@/lib/workspace/window/agentSessionWindowPaneMirrors";
import { publishAgentSessionRehost } from "@/lib/workspace/window/agentSessionWindowRehost";
import type { Agent } from "@/types";

/** Source pane side: publishes the pre-update Host rehost strip this pane
 * owns to the large window that shows the pane. */
export function useAgentSessionRehostPublication(
	paneId: string,
	agent: Agent | undefined,
): void {
	const updateAgentId = managedAgentBuildRehostSource(agent);
	const refreshing = usePaneActionPending(paneId, "rehost");
	const { offer, held, refused, stoppedAt } = usePaneAgentUpdate(updateAgentId);
	const surface = useMemo<NativeAgentRehostSurface | undefined>(() => {
		if (!updateAgentId) return undefined;
		return {
			presentation: buildNativeAgentRehostPresentation({
				refreshing,
				offer,
				held,
				refused,
				stoppedAt,
			}),
			run: async () => {
				if (!offer) return;
				addAgentUpdate(offer, agentUpdateBackend);
			},
		};
	}, [updateAgentId, refreshing, offer, held, refused, stoppedAt]);
	useAgentSessionPanePublication(paneId, surface, publishAgentSessionRehost);
}

/** Large window side: mirrors the source pane's rehost strip and runs Update
 * through the source window's single Update agents run. */
export function useAgentSessionWindowRehost(
	route: AgentSessionWindowRoute,
): NativeAgentRehostSurface | undefined {
	const { agentId, sourceWindowLabel, sourcePaneOwnerId } = route;
	const mirror = useMemo(
		() =>
			agentSessionWindowRehost({
				agentId,
				sourceWindowLabel,
				...(sourcePaneOwnerId ? { sourcePaneOwnerId } : {}),
			}),
		[agentId, sourceWindowLabel, sourcePaneOwnerId],
	);
	const presentation = useAgentSessionPaneMirror(mirror);
	const [undelivered, setUndelivered] = useState<{
		mirror: typeof mirror;
		message: string;
	}>();
	if (!mirror || !presentation) return undefined;
	const failureMessage =
		undelivered && undelivered.mirror === mirror
			? undelivered.message
			: undefined;
	return {
		presentation: failureMessage
			? {
					...presentation,
					refused: true,
					rowText: failureMessage,
				}
			: presentation,
		run: async (command) => {
			setUndelivered(undefined);
			try {
				await mirror.run(command);
			} catch (error) {
				setUndelivered({
					mirror,
					message: error instanceof Error ? error.message : String(error),
				});
			}
		},
	};
}
