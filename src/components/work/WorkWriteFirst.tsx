import { useState } from "react";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { ChatComposerSendButton, ChatComposerShell } from "@/components/agents/chat/ChatComposerShell";
import { useChatContentTypography } from "@/components/agents/chat/useChatContentTypography";
import { PaneEmptyState } from "@/components/common/PaneEmptyState";
import { TeamNoticeText } from "@/components/team/TeamNotice";
import { t } from "@/lib/i18n";
import { draftPlace, useComposerDrafts } from "@/lib/team/composerDrafts";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import type { TeamNotice } from "@/lib/team/teamModel";
import { writeFirst } from "@/lib/work/writeFirst";

/** A post the person's device keeps and sends again: it shows in the
 * conversation, not in a box. */
const NOT_SENT = "not_sent";

/** The box for an agent that has not written to the person and shows no
 * box of its provider's (#3111): the first send opens their conversation,
 * which then stands here. A refusal after it opened hands the words to that
 * conversation's own box, with why. */
export function WorkWriteFirst({ profile, agentId, name }: { profile: string; agentId: string; name: string }) {
	const [body, setBody] = useState("");
	const [sending, setSending] = useState(false);
	const [notice, setNotice] = useState<TeamNotice>();
	// The size the conversation's box writes in, once it stands here.
	const { fontSize, lineHeight } = useChatContentTypography();
	const placeholder = name ? t("team.composer.placeholder", { name }) : t("team.composer.placeholderUnnamed");
	const submit = async () => {
		if (sending || !body.trim()) return;
		setSending(true);
		setNotice(undefined);
		const outcome = await writeFirst(directConversations(), { profile, agentId }, body);
		if (!outcome.taken && outcome.conversation && outcome.notice.reason !== NOT_SENT) {
			// The conversation stands here now: its box has the words and why.
			const { notice } = outcome;
			useComposerDrafts.getState().change(draftPlace(outcome.conversation), () => ({ body, notice }));
		}
		setSending(false);
		if (outcome.taken || outcome.conversation) setBody("");
		else setNotice(outcome.notice);
	};
	return (
		<div className="@container/chat flex min-h-0 min-w-0 flex-1 flex-col" style={{ fontSize, lineHeight }}>
			<PaneEmptyState title={t("work.conversation.nothingYet")} />
			<ChatComposerShell
				layout="start"
				onSubmit={() => void submit()}
				notices={
					notice && (
						<ChatAlert
							tone="warn"
							role="status"
							className="mb-2"
							dismiss={{ label: t("common.close"), onClick: () => setNotice(undefined) }}
						>
							<TeamNoticeText notice={notice} />
						</ChatAlert>
					)
				}
				input={{
					value: body,
					placeholder,
					"aria-label": placeholder,
					// Read-only while it sends, so the field keeps focus.
					readOnly: sending,
					"aria-busy": sending || undefined,
					onValueChange: setBody,
				}}
				action={<ChatComposerSendButton disabled={sending || !body.trim()} />}
			/>
		</div>
	);
}
