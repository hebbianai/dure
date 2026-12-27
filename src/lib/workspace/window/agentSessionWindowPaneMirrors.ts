import {
	type AgentSessionWindowCommandBackend,
	AgentSessionWindowClosedError,
	type AgentSessionWindowRoute,
	requestAgentSessionPaneChannelStep,
} from "./agentSessionWindowCommand";
import { AgentSessionWindowCommandError } from "./agentSessionWindowCommandRefusal";
import {
	type AgentSessionChatPaneMirror,
	agentSessionChatPaneMirror,
} from "./agentSessionWindowChatPane";
import {
	type AgentSessionLaunchSelectionMirror,
	agentSessionLaunchSelectionMirror,
} from "./agentSessionWindowLaunchSelection";
import type { AgentSessionPaneChannelStep } from "./agentSessionWindowPaneChannels";
import { agentSessionRehost } from "./agentSessionWindowRehost";
import { parseLargeViewSourcePaneOwnerId } from "./largeViewReturnSourceCoordinator";

/** A large window's view of a surface its source pane publishes, followed as
 * it changes, with every command run in the window that owns the source pane.
 * Undefined while the window does not know its source pane. */
function sourcePaneMirror<Command extends AgentSessionPaneChannelStep, Mirror>(
	route: AgentSessionWindowRoute,
	mirror: (
		source: { sourceWindowLabel: string; paneId: string },
		send: (command: Command) => Promise<{ readonly kind: string }>,
	) => Mirror,
	transport?: AgentSessionWindowCommandBackend,
	key?: string,
): Mirror | undefined {
	const source = route.sourcePaneOwnerId
		? parseLargeViewSourcePaneOwnerId(route.sourcePaneOwnerId)
		: undefined;
	if (!source) return undefined;
	return mirror(
		{ sourceWindowLabel: route.sourceWindowLabel, paneId: key ?? source.panelId },
		async (command) => {
			try {
				return await requestAgentSessionPaneChannelStep(
					route,
					command,
					transport,
				);
			} catch (error) {
				// A closed window or a pane that refused the watch has no
				// presentation. Silence from an older window proves neither.
				if (
					command.step === "watch" &&
					(error instanceof AgentSessionWindowClosedError ||
						error instanceof AgentSessionWindowCommandError)
				) {
					return {
						kind: `${command.action}_watched`,
						sequence: 0,
						presentation: null,
					};
				}
				throw error;
			}
		},
	);
}

/** A large window's launch pills: the source pane's presentation, followed as
 * it changes, and every pill command run in the window that owns the pane. */
export function agentSessionWindowLaunchSelection(
	route: AgentSessionWindowRoute,
	transport?: AgentSessionWindowCommandBackend,
): AgentSessionLaunchSelectionMirror | undefined {
	return sourcePaneMirror(route, agentSessionLaunchSelectionMirror, transport);
}

/** A large window's Chat pane: the source Chat pane's toolbar, recovery and
 * new-conversation state, with every command run on that pane's handlers. */
export function agentSessionWindowChatPane(
	route: AgentSessionWindowRoute,
	transport?: AgentSessionWindowCommandBackend,
): AgentSessionChatPaneMirror | undefined {
	return sourcePaneMirror(route, agentSessionChatPaneMirror, transport);
}

export function agentSessionWindowRehost(
	route: AgentSessionWindowRoute,
	transport?: AgentSessionWindowCommandBackend,
) {
	return sourcePaneMirror(route, agentSessionRehost.mirror, transport, route.agentId);
}
