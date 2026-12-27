import { useEffect, useRef } from "react";
import { applySemanticProjectionRecord } from "@/components/terminal/structured/structuredSemanticProjectionCommit";
import { useStructuredTerminalEvents } from "@/components/terminal/structured/useStructuredTerminalEvents";
import type { TerminalViewProps } from "@/components/terminal/TerminalViewProps";
import type { SessionAgentRuntimeObservation } from "@/lib/sessions/runtime/sessionRuntimeStoreSlice";
import { publishHmuxPaneHealthObservation } from "@/lib/terminal/hmuxPaneHealthStore";
import { watchReleasedTerminal } from "@/lib/terminal/releasedTerminalWatch";
import { observeStructuredPaneClose } from "@/lib/terminal/structuredPaneCloseLifetime";
import type { HmuxPaneBindingV1 } from "@/lib/terminal/terminalBinding";
import { useStore } from "@/store";

export type ReleasedTerminalWatchProps = Pick<
	TerminalViewProps,
	| "sessionId"
	| "providerHint"
	| "onRemoteManagedStarted"
	| "onProviderConversationIdentity"
	| "onWorkingDirectory"
	| "onHmuxSessionExit"
	| "paneApi"
> & {
	readonly binding: HmuxPaneBindingV1;
	readonly surfaceId: string;
	readonly desktopId?: string;
	readonly paneHealthId?: string;
};

/** Stands for a free terminal while its view is released, so that a program in
 * it that needs the person still says so. An agent's own terminal needs none:
 * the main window observes every managed agent. */
export function useReleasedTerminalWatch(
	props: ReleasedTerminalWatchProps,
): void {
	const { binding, sessionId, providerHint, onRemoteManagedStarted } = props;
	const { surfaceId, desktopId, paneApi } = props;
	const nowhere = useRef<HTMLDivElement | null>(null);
	const onEvent = useStructuredTerminalEvents({
		sessionId,
		providerHint,
		binding,
		containerRef: nowhere,
		allowOsc52: false,
		onRemoteManagedStarted,
	});
	const latest = useRef({ ...props, onEvent });
	latest.current = { ...props, onEvent };
	// The same session under a new binding object is the same connection.
	const bindingKey = JSON.stringify(binding);

	useEffect(() => {
		const watched = JSON.parse(bindingKey) as HmuxPaneBindingV1;
		const { sessionId: watchedSession } = watched;
		let observation: SessionAgentRuntimeObservation | undefined;
		const forget = () => {
			observation?.dispose();
			observation = undefined;
		};
		const start = () => watchReleasedTerminal({
			surfaceId,
			binding: watched,
			sshHosts: () => useStore.getState().sshHosts,
			onConnecting: () => {
				forget();
				observation = useStore
					.getState()
					.beginSessionAgentRuntimeObservation(watchedSession);
			},
			onEvent: (event) => latest.current.onEvent(event),
			onTitle: (title) =>
				useStore.getState().setSessionTitle(watchedSession, title),
			onExit: (receipt) => {
				const { paneHealthId, onHmuxSessionExit } = latest.current;
				// The tab of a pane behind another one says it too.
				if (paneHealthId) {
					publishHmuxPaneHealthObservation(paneHealthId, {
						kind: "connection",
						state: "ended",
					});
				}
				onHmuxSessionExit?.(receipt);
			},
			onFact: (record, terminalEpoch) => {
				const store = useStore.getState();
				if (record.kind === "provider_conversation_identity") {
					store.setSessionAgent(
						record.identity.sessionId,
						record.identity.providerId,
					);
					latest.current.onProviderConversationIdentity?.(
						record.identity,
						watched,
					);
					return;
				}
				applySemanticProjectionRecord({
					record,
					fence: {
						sessionId: watchedSession,
						terminalEpoch,
						attachmentToken: bindingKey,
					},
					currentAttachmentToken: bindingKey,
					reject: (reason) => {
						throw new Error(reason);
					},
					commits: {
						agentIdentity: (id, identity) =>
							store.setSessionAgent(id, identity.agent),
						agentRuntimeState: (_id, state) => observation?.publish(state),
						workingDirectory: (id, workingDirectory) => {
							store.setSessionCwd(id, workingDirectory.path);
							latest.current.onWorkingDirectory?.(workingDirectory, watched);
						},
					},
				});
			},
		});
		let stop = start();
		let mounted = true;
		// A close waits until this let go, as it does for the pane's view.
		const stopObservingClose = observeStructuredPaneClose({
			desktopId,
			paneApi,
			binding: watched,
			retire: () => stop(),
			resume: () => {
				if (mounted) stop = start();
			},
		});
		return () => {
			mounted = false;
			forget();
			void stop().then(stopObservingClose);
		};
	}, [bindingKey, surfaceId, desktopId, paneApi]);
}
