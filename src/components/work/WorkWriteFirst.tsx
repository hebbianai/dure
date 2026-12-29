import { type ReactNode, useLayoutEffect, useRef } from "react";
import { useAgentChatDraft } from "@/components/agents/chat/useAgentChatDraft";
import { useChatContentTypography } from "@/components/agents/chat/useChatContentTypography";
import { PaneEmptyState } from "@/components/common/PaneEmptyState";
import { FileDropArea } from "@/components/files/FileDropArea";
import { useIndexedAgent } from "@/components/agents/useAgentIndex";
import { WorkStoppedAgent } from "@/components/work/WorkStoppedAgent";
import { WorkUnfinishedBar } from "@/components/work/WorkUnfinishedBar";
import { WorkConversationAway, WorkConversationEmpty } from "@/components/work/WorkConversationWait";
import { AgentContinuesLine } from "@/components/team/AgentContinuesLine";
import { AgentWaitBar } from "@/components/team/TeamAgentNow";
import { MessageComposer } from "@/components/team/TeamComposer";
import { useWorkAgentFileContext } from "@/components/work/useWorkFileMentions";
import { useWorkNeedsSignIn } from "@/components/work/useWorkNeedsSignIn";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import {
	agentBackendProfileId,
	agentManagerBackendProfileId,
} from "@/lib/agents/agentBackendProfile";
import { agentNowAllowsUnfinished } from "@/lib/work/unfinishedNotice";
import { nativeAgentChatDraftIdentity } from "@/lib/agents/chat/nativeAgentChat";
import { chatDraftIsEmpty } from "@/lib/agents/chat/workMessageDraft";
import { useComposerDrafts } from "@/lib/team/composerDrafts";
import type { AgentNow } from "@/lib/work/agentNow";
import { t } from "@/lib/i18n";
import type { NativeSearchFileContext } from "@/lib/search/nativeSearchCatalog";
import { sendWriteFirstDraft, writeFirstPlace } from "@/lib/work/sendWriteFirst";
import type { Agent } from "@/types";

/** A wake can replace the first box while the person writes. Move an
 * unsent draft only into an empty prompt. Keep a separate box for a
 * second draft or a send whose answer still belongs to the first box. */
export function WorkFirstDraftOnWake({ agent, profile, name }: {
	agent: Agent;
	profile: string;
	name: string;
}) {
	const here = writeFirstPlace(profile, agent.id);
	const hasDraft = useComposerDrafts((state) => state.drafts.has(here));
	const live = useAgentChatDraft(nativeAgentChatDraftIdentity(agent));
	const fileContext = useWorkAgentFileContext(agent);
	const checked = useRef<string | undefined>(undefined);
	useLayoutEffect(() => {
		// Decide once when the prompt appears. Clearing an existing live
		// draft later must not pull a second message into that box.
		if (checked.current === here || !live.mayEdit() || !live.isCurrent()) return;
		checked.current = here;
		const { drafts, change } = useComposerDrafts.getState();
		const first = drafts.get(here);
		if (!first || first.sending || first.notice || !chatDraftIsEmpty(live.draft)) return;
		const attachments = first.files.flatMap(({ fileName, dataB64 }) =>
			dataB64 === undefined ? [] : [{ fileName, dataB64 }],
		);
		if (attachments.length !== first.files.length) return;
		live.updateDraft(() => ({ text: first.body, attachments }));
		change(here, () => ({ body: "", files: [] }));
	}, [here, live]);
	return hasDraft ? (
		<WorkWriteFirst profile={profile} name={name} agentId={agent.id} fileContext={fileContext} placement="transcript" />
	) : null;
}

/** A leftover first-message box when the conversation already appeared:
 * shown only if its draft stayed behind (sending, refused, or non-empty target). */
export function WorkFirstDraftLeftover({ profile, agentId, name, fileContext }: {
	profile: string;
	agentId?: string;
	name: string;
	fileContext?: NativeSearchFileContext;
}) {
	const here = agentId ? writeFirstPlace(profile, agentId) : undefined;
	const hasDraft = useComposerDrafts((state) => here !== undefined && state.drafts.has(here));
	return hasDraft && agentId ? (
		<WorkWriteFirst profile={profile} agentId={agentId} name={name} fileContext={fileContext} placement="conversation" />
	) : null;
}

/** The box for an agent that has not written to the person and shows no
 * box of its provider's (#3111). The first send opens their conversation
 * unless the app writes to the terminal itself (#5113). */
export function WorkWriteFirst({
	profile,
	agentId,
	name,
	now,
	writeInTerminal = false,
	onTerminalSent,
	reviewAction,
	fileContext,
	placement = "standalone",
}: {
	profile: string;
	agentId: string;
	name: string;
	now?: AgentNow;
	writeInTerminal?: boolean;
	onTerminalSent?: () => void;
	reviewAction?: ReactNode;
	fileContext?: NativeSearchFileContext;
	placement?: "standalone" | "status" | "transcript" | "conversation";
}) {
	const here = writeFirstPlace(profile, agentId);
	const { fontSize, lineHeight } = useChatContentTypography();
	const agent = useIndexedAgent(agentId);
	const needed = useWorkNeedsSignIn(agent);
	const displayState = useAgentAttention((state) =>
		agent ? state.displayStates[agent.id] : undefined,
	);
	const restingAfterFailure = useAgentAttention((state) =>
		agent ? Boolean(state.restingAfterFailure[agent.id]) : false,
	);
	const unfinishedProfile = agent
		? agentManagerBackendProfileId(agent)
		: profile;
	const showUnfinished =
		placement === "standalone" &&
		unfinishedProfile !== undefined &&
		agentNowAllowsUnfinished(now, {
			displayState: agent ? displayState : undefined,
			needsSignIn: needed.signIn,
			restingAfterFailure,
		});
	// The person may switch rows or open the terminal while the write is pending.
	const reveal = useRef<{ place: string; open: () => void } | undefined>(undefined);
	useLayoutEffect(() => {
		if (!writeInTerminal || !onTerminalSent) return;
		reveal.current = { place: here, open: onTerminalSent };
		return () => { reveal.current = undefined; };
	}, [here, writeInTerminal, onTerminalSent]);
	const send = async () => {
		const sent = await sendWriteFirstDraft(here, { profile, agentId });
		if (writeInTerminal && (sent?.taken || sent?.resumed) && reveal.current?.place === here) reveal.current.open();
	};
	const waits = now?.kind === "waits" && <AgentWaitBar display={now.display} reported={now.reported} stop={now.stop} />;
	return (
		<FileDropArea
			className={placement === "standalone" ? "@container/chat flex min-h-0 min-w-0 flex-1 flex-col" : "@container/chat min-w-0"}
			style={{ fontSize, lineHeight }}
		>
			{placement === "standalone" && (writeInTerminal
				? <PaneEmptyState title={t("work.conversation.inTerminal")} />
				: <WorkConversationEmpty profile={profile} />)}
			{waits && agent && agentBackendProfileId(agent) === profile && now.display === "error" ? <WorkStoppedAgent agent={agent}>{waits}</WorkStoppedAgent> : waits}
			{now?.kind === "continues" && <AgentContinuesLine atMs={now.atMs} fault={now.fault} />}
			{showUnfinished && (
				<WorkUnfinishedBar profile={unfinishedProfile} agentId={agentId} />
			)}
			{placement !== "conversation" && !writeInTerminal && <WorkConversationAway profile={profile} />}
			{reviewAction}
			<MessageComposer
				layout={placement === "transcript" ? "centered" : "start"}
				here={here}
				placeholder={name ? t("team.composer.placeholder", { name }) : t("team.composer.placeholderUnnamed")}
				fileContext={fileContext}
				controls={{ write: true, upload: true, mentionPeople: false, mentionAgents: false }}
				send={send}
				focusOnSubmit={writeInTerminal}
			/>
		</FileDropArea>
	);
}
