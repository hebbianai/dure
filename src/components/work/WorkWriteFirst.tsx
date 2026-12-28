import { useLayoutEffect, useRef } from "react";
import { useAgentChatDraft } from "@/components/agents/chat/useAgentChatDraft";
import { useChatContentTypography } from "@/components/agents/chat/useChatContentTypography";
import { PaneEmptyState } from "@/components/common/PaneEmptyState";
import { FileDropArea } from "@/components/files/FileDropArea";
import { useIndexedAgent } from "@/components/agents/useAgentIndex";
import { WorkStoppedAgent } from "@/components/work/WorkStoppedAgent";
import { WorkConversationAway } from "@/components/work/WorkConversationWait";
import { AgentContinuesLine } from "@/components/team/AgentContinuesLine";
import { AgentWaitBar } from "@/components/team/TeamAgentNow";
import { MessageComposer } from "@/components/team/TeamComposer";
import { useWorkAgentFileContext } from "@/components/work/useWorkFileMentions";
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { nativeAgentChatDraftIdentity } from "@/lib/agents/chat/nativeAgentChat";
import { chatDraftIsEmpty } from "@/lib/agents/chat/workMessageDraft";
import { draftPlace, useComposerDrafts } from "@/lib/team/composerDrafts";
import type { ConversationKey } from "@/lib/team/teamModel";
import type { AgentNow } from "@/lib/work/agentNow";
import { t } from "@/lib/i18n";
import type { NativeSearchFileContext } from "@/lib/search/nativeSearchCatalog";
import { sendWriteFirstDraft, writeFirstPlace } from "@/lib/work/sendWriteFirst";
import type { Agent } from "@/types";

/** The agent can write first while the person is still drafting. A send
 * in progress keeps its draft until the backend answers. */
export function useFirstDraftInConversation(profile: string, agentId: string | undefined, conversation: ConversationKey) {
	const from = agentId && writeFirstPlace(profile, agentId);
	const first = useComposerDrafts((state) => from ? state.drafts.get(from) : undefined);
	useLayoutEffect(() => {
		if (!from || !first || first.sending || (!first.body && !first.files.length)) return;
		const to = draftPlace(conversation);
		useComposerDrafts.setState((state) => {
			if (state.drafts.get(from) !== first || state.drafts.has(to)) return state;
			const drafts = new Map(state.drafts);
			drafts.delete(from);
			return { drafts: drafts.set(to, first) };
		});
	}, [from, first, conversation]);
}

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

/** The box for an agent that has not written to the person and shows no
 * box of its provider's (#3111): the first send opens their conversation,
 * which then stands here. A conversation is listed once a message is in it,
 * so a refused first send stays in this box, with why. */
export function WorkWriteFirst({
	profile,
	agentId,
	name,
	now,
	fileContext,
	placement = "standalone",
}: {
	profile: string;
	agentId: string;
	name: string;
	now?: AgentNow;
	fileContext?: NativeSearchFileContext;
	placement?: "standalone" | "status" | "transcript";
}) {
	const here = writeFirstPlace(profile, agentId);
	const { fontSize, lineHeight } = useChatContentTypography();
	const agent = useIndexedAgent(agentId);
	const waits = now?.kind === "waits" && <AgentWaitBar display={now.display} reported={now.reported} stop={now.stop} />;
	return (
		<FileDropArea
			className={placement === "standalone" ? "@container/chat flex min-h-0 min-w-0 flex-1 flex-col" : "@container/chat min-w-0"}
			style={{ fontSize, lineHeight }}
		>
			{placement === "standalone" && <PaneEmptyState title={t("work.conversation.nothingYet")} />}
			{waits && agent && agentBackendProfileId(agent) === profile && now.display === "error" ? <WorkStoppedAgent agent={agent}>{waits}</WorkStoppedAgent> : waits}
			{now?.kind === "continues" && <AgentContinuesLine atMs={now.atMs} fault={now.fault} />}
			<WorkConversationAway profile={profile} />
			<MessageComposer
				layout={placement === "transcript" ? "centered" : "start"}
				here={here}
				placeholder={name ? t("team.composer.placeholder", { name }) : t("team.composer.placeholderUnnamed")}
				fileContext={fileContext}
				controls={{ write: true, upload: true, mentionPeople: false, mentionAgents: false }}
				send={() => sendWriteFirstDraft(here, { profile, agentId })}
			/>
		</FileDropArea>
	);
}
