import { useChatContentTypography } from "@/components/agents/chat/useChatContentTypography";
import { PaneEmptyState } from "@/components/common/PaneEmptyState";
import { FileDropArea } from "@/components/files/FileDropArea";
import { WorkConversationAway } from "@/components/work/WorkConversationWait";
import { AgentWaitBar } from "@/components/team/TeamAgentNow";
import { MessageComposer } from "@/components/team/TeamComposer";
import type { AgentNow } from "@/lib/work/agentNow";
import { t } from "@/lib/i18n";
import type { NativeSearchFileContext } from "@/lib/search/nativeSearchCatalog";
import { sendWriteFirstDraft, writeFirstPlace } from "@/lib/work/sendWriteFirst";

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
}: {
	profile: string;
	agentId: string;
	name: string;
	now?: AgentNow;
	fileContext?: NativeSearchFileContext;
}) {
	const here = writeFirstPlace(profile, agentId);
	const { fontSize, lineHeight } = useChatContentTypography();
	return (
		<FileDropArea className="@container/chat flex min-h-0 min-w-0 flex-1 flex-col" style={{ fontSize, lineHeight }}>
			<PaneEmptyState title={t("work.conversation.nothingYet")} />
			{now?.kind === "waits" && <AgentWaitBar display={now.display} reported={now.reported} />}
			<WorkConversationAway profile={profile} />
			<MessageComposer
				here={here}
				placeholder={name ? t("team.composer.placeholder", { name }) : t("team.composer.placeholderUnnamed")}
				fileContext={fileContext}
				controls={{ write: true, upload: true, mentionPeople: false, mentionAgents: false }}
				send={() => sendWriteFirstDraft(here, { profile, agentId })}
			/>
		</FileDropArea>
	);
}
