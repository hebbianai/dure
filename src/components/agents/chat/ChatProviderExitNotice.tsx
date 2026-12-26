import { useEffect, useReducer } from "react";
import { ActionErrorText } from "@/components/agents/chat/ActionErrorText";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { useChatRestingSince } from "@/components/agents/chat/useChatRestingSince";
import { resumableCloudThread } from "@/lib/agents/chat/conversationPresentationState";
import { t } from "@/lib/i18n";
import { Button } from "@/components/ui/button";
import {
	type ChatProviderExit,
	exitResume,
} from "@/lib/agents/chat/agentChatRuntimeRecovery";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import { presentProviderExit } from "@/lib/agents/chat/providerExitPresentation";

/** The strip that heads the composer while its provider has exited: what
 * ended and how, why it ended, what became of the last Resume, and Resume,
 * which restarts the provider on the same conversation with nothing sent. A
 * message sent here restarts it too, which reads as a Resume that runs; where the backend refused one, the
 * strip says that the draft stays until a Resume. */
export function ChatProviderExitNotice({
	exit,
	session,
	sendRefused,
	disabled,
}: {
	exit: ChatProviderExit;
	session: Pick<
		AgentChatSessionView,
		| "page"
		| "providerResume"
		| "queuedMessages"
		| "startingForInput"
		| "runtimeWait"
		| "resumeProvider"
	>;
	/** The backend refused a message for this exit. */
	sendRefused: boolean;
	/** Nothing can be asked of the backend right now. */
	disabled: boolean;
}) {
	const notice = presentProviderExit(
		exit,
		exitResume(session, exit),
		sendRefused,
		undefined,
		useChatRestingSince(session),
	);
	// While the backend holds the session (#3099), Resume waits for the time
	// the notice names, and comes back on its own then.
	const [, held] = useReducer((count: number) => count + 1, 0);
	const heldUntilMs = notice.heldUntilMs;
	useEffect(() => {
		if (heldUntilMs === undefined) return;
		const timer = setTimeout(held, Math.max(0, heldUntilMs - Date.now()));
		return () => clearTimeout(timer);
	}, [heldUntilMs]);
	const page = session.page;
	if (
		page?.place?.kind === "cloud" &&
		!resumableCloudThread(page.binding.providerId, !!page.binding.providerConversationRef)
	) {
		return (
			<ChatAlert tone="warn" surface="strip" role="status">
				{t("agents.restart.cloudEnded")}
			</ChatAlert>
		);
	}
	return (
		<ChatAlert
			tone={notice.resting ? "neutral" : "warn"}
			surface="strip"
			role="status"
			action={
				<Button
					type="button"
					size="xs"
					variant={notice.resting ? "outline" : "attention"}
					disabled={disabled || notice.pending || heldUntilMs !== undefined}
					onClick={() => void session.resumeProvider().catch(() => {})}
				>
					{notice.action}
				</Button>
			}
		>
			<ActionErrorText className="block" presentation={notice.ended} />
			{[notice.cause, notice.outcome].map(
				(line) =>
					line && (
						<ActionErrorText
							key={line.message}
							className="block text-muted-foreground"
							presentation={line}
						/>
					),
			)}
		</ChatAlert>
	);
}
