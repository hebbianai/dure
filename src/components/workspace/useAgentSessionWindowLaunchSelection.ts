import { useMemo, useState } from "react";
import {
	useAgentSessionPaneMirror,
	useAgentSessionPanePublication,
} from "@/components/workspace/useAgentSessionPaneChannel";
import type { AgentLaunchSelectionSurface } from "@/lib/agents/agentLaunchSelectionSurface";
import {
	type AgentRuntimeLaunchFailure,
	agentRuntimeLaunchFailure,
} from "@/lib/agents/agentRuntimeLaunchSelection";
import type { AgentSessionWindowRoute } from "@/lib/workspace/window/agentSessionWindowCommand";
import {
	type AgentSessionLaunchSelectionMirror,
	agentPaneLaunchSelection,
	publishAgentSessionLaunchSelection,
} from "@/lib/workspace/window/agentSessionWindowLaunchSelection";
import { agentSessionWindowLaunchSelection } from "@/lib/workspace/window/agentSessionWindowPaneMirrors";

/** Source pane side: publishes the launch pills this pane owns to the large
 * window that shows the pane, for as long as the pane is mounted. */
export function useAgentSessionLaunchSelectionPublication(
	paneId: string,
	surface: AgentLaunchSelectionSurface | undefined,
): void {
	useAgentSessionPanePublication(
		paneId,
		surface,
		publishAgentSessionLaunchSelection,
	);
}

/** Large window side: the source pane's launch pills. The presentation is
 * the one the source pane publishes, and every command runs there. */
export function useAgentSessionWindowLaunchSelection(
	route: AgentSessionWindowRoute,
): AgentLaunchSelectionSurface | undefined {
	const { agentId, sourceWindowLabel, sourcePaneOwnerId } = route;
	const mirror = useMemo(
		() =>
			agentSessionWindowLaunchSelection({
				agentId,
				sourceWindowLabel,
				...(sourcePaneOwnerId ? { sourcePaneOwnerId } : {}),
			}),
		[agentId, sourceWindowLabel, sourcePaneOwnerId],
	);
	return useMirroredLaunchSelection(mirror);
}

/** Elsewhere in the pane's own window, such as the Work view: the launch
 * pills `paneId` publishes, and every command run on its handlers. None while
 * this window has no such pane or the pane offers none. */
export function useAgentPaneLaunchSelection(
	paneId: string | undefined,
): AgentLaunchSelectionSurface | undefined {
	const mirror = useMemo(
		() => (paneId ? agentPaneLaunchSelection(paneId) : undefined),
		[paneId],
	);
	return useMirroredLaunchSelection(mirror);
}

/** A pane's launch pills as a mirror follows them. Only a command the mirror
 * could not deliver is reported here; the pane reports its own failures. */
function useMirroredLaunchSelection(
	mirror: AgentSessionLaunchSelectionMirror | undefined,
): AgentLaunchSelectionSurface | undefined {
	const presentation = useAgentSessionPaneMirror(mirror);
	const [undelivered, setUndelivered] = useState<{
		mirror: typeof mirror;
		failure: AgentRuntimeLaunchFailure;
	}>();
	if (!mirror || !presentation) return undefined;
	const failure =
		undelivered && undelivered.mirror === mirror
			? undelivered.failure
			: undefined;
	return {
		presentation: failure
			? {
					...presentation,
					error: failure.detail,
					errorMessage: failure.message,
				}
			: presentation,
		run: async (command) => {
			if (command.kind === "dismiss_error" && failure) {
				setUndelivered(undefined);
				return;
			}
			setUndelivered(undefined);
			try {
				await mirror.run(command);
			} catch (error) {
				setUndelivered({ mirror, failure: agentRuntimeLaunchFailure(error) });
			}
		},
	};
}
