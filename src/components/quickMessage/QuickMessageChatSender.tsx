import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useAgentChatSession } from "@/components/agents/chat/useAgentChatSession";
import { useChatComposerSend } from "@/components/agents/chat/useChatComposerSend";
import { useAgentRevealTargets } from "@/components/agents/useNextUp";
import { useQuickPromptPortReturned, useQuickPromptSubmit } from "@/components/quickMessage/useQuickPromptPort";
import { useAgentLaunchPaneId } from "@/components/work/useAgentLaunchPaneId";
import { useWorkChatComposerInputs } from "@/components/work/useWorkChatComposerInputs";
import type { AgentStructuredInteractionProfileV1 } from "@/lib/agents/chat/agentInteractionProfile";
import { pendingRequestLine } from "@/lib/agents/chat/agentPendingPresentation";
import { dureCommandNamed } from "@/lib/agents/chat/slashCommands";
import { usePreviousBackendStore } from "@/lib/platform/previousBackend";
import { quickChatSays } from "@/lib/quickMessage/quickMessageChat";
import { useQuickPrompt } from "@/lib/quickMessage/quickMessagePrompt";
import type { QuickFailure } from "@/lib/quickMessage/quickMessageProtocol";
import type { Agent } from "@/types";

/** The Chat composer of the agent the quick message box writes to (#3098),
 * run with nothing drawn, in the window that keeps the box's host. It
 * stands only while the box is open with that Chat agent chosen
 * (QuickMessagePromptSender chooses it), and goes when the box closes or
 * another is chosen.
 *
 * It runs what Work's column for the agent runs (WorkChatConversation): the
 * window's shared lease on the agent's session, what Work gives the
 * composer (its cloud, where its files go, the pills of its pane), and the
 * composer's one send (`useChatComposerSend`) over the one draft. So a
 * message sent from the pane, from Work or from the box is sent by the same
 * function, under the same rules, once.
 *
 * It shows nobody the conversation: it mounts no transcript, marks nothing
 * read, says no view of it, and asks the backend for nothing that Work's
 * column would not ask. What the composer would show around its field is
 * said in the box's one line (`quickChatSays`): a rule that closes Send for
 * now in the composer's words, and what only Dure can do with the way
 * there. It answers no request, resumes no provider and retries nothing:
 * those stay in Dure. */
export function QuickMessageChatSender({
	row,
	agent,
	profile,
}: {
	row: string;
	agent: Agent;
	profile: AgentStructuredInteractionProfileV1;
}) {
	const session = useAgentChatSession(agent.id, profile);
	// The agent's pane whose launch pills the composer follows, as Work's
	// column finds it: a pick there that waits for the backend holds Send.
	const agentIds = useMemo(() => [agent.id], [agent.id]);
	const target = useAgentRevealTargets(agentIds).get(agent.id);
	const launchPaneId = useAgentLaunchPaneId(agent.id, target?.kind === "pane" ? target.panelId : undefined);
	const { cloud, disabled, attachmentTarget, launchSelection } = useWorkChatComposerInputs(agent, session, launchPaneId);
	// No `/clear` and no `/model` here: the box has neither a new conversation
	// nor a model pill. The draft that names one is not sent (below).
	const send = useChatComposerSend({ session, disabled, attachmentTarget, launchSelection });

	const updatingData = usePreviousBackendStore(
		({ shown }) => session.draftIdentity.backendProfileId === "local" && shown.updatingData,
	);
	const waits = session.page?.pendingRequests[0]?.request;
	// In a message of Work's a slash is the person's text, as in the composer.
	const named = send.editsWorkMessage ? undefined : dureCommandNamed(send.draft);
	// Whether it has said anything of Send since it stands: until then a
	// session that is still connecting says nothing, and after that it says
	// that it connects.
	const [said, setSaid] = useState(false);
	const says = quickChatSays({
		send: send.gate.send,
		phase: session.phase,
		reconnecting: session.reconnecting,
		read: session.page !== undefined,
		error: session.error,
		actionError: session.actionError,
		said,
		updatingData,
		lostThreadIn: disabled && cloud ? cloud.reviewIn : undefined,
		uploadingHost: send.uploadingHost,
		exitedSendReturning: send.exitedSendReturning,
		exitedSendRefused: send.exitedSendRefused,
		waitsFor: waits && pendingRequestLine(waits),
		command: named === undefined ? undefined : { named, words: send.draft },
		editsWorkMessage: send.editsWorkMessage,
	});
	if (!says.unread && !said) setSaid(true);

	// The host asks with no button to read: Send's gate is read here as the
	// composer's button reads it, at the render that shows the draft the host
	// wrote. A refused Send is over: nothing goes later by itself.
	const submit = useQuickPromptSubmit(async () => (says.held === undefined ? send.submit() : undefined));
	const latest = useRef(send);
	latest.current = send;
	const edited = useCallback(() => latest.current.dismissCommandNotice(), []);

	// Files that could not be saved or a send the session gave back, then a
	// provider's command that did not run, in the composer's own words.
	const { attachmentError, commandNotice } = send;
	const failure = useMemo((): QuickFailure | undefined => {
		if (attachmentError) {
			return {
				message: attachmentError.message,
				...(attachmentError.detail === undefined ? {} : { detail: attachmentError.detail }),
				...(attachmentError.cause === undefined ? {} : { cause: attachmentError.cause }),
				...(attachmentError.atMs === undefined ? {} : { atMs: attachmentError.atMs }),
			};
		}
		return commandNotice ? { message: commandNotice } : undefined;
	}, [attachmentError?.message, attachmentError?.detail, attachmentError?.cause, attachmentError?.atMs, commandNotice]);

	const { held, heldForWords, unread, inDure, inDurePane, sending } = says;
	useEffect(() => {
		useQuickPrompt.getState().hand({
			row,
			...(held === undefined ? {} : { held }),
			...(heldForWords === undefined ? {} : { heldForWords }),
			...(unread ? { unread: true as const } : {}),
			...(inDure === undefined ? {} : { inDure }),
			...(inDurePane ? { inDurePane } : {}),
			failure,
			sending,
			submit,
			edited,
		});
	}, [row, held, heldForWords, unread, inDure, inDurePane, failure, sending, submit, edited]);
	useQuickPromptPortReturned(row);
	return null;
}
