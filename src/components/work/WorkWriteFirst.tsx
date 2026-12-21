import { useEffect } from "react";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { ChatComposerSendButton, ChatComposerShell } from "@/components/agents/chat/ChatComposerShell";
import { useChatContentTypography } from "@/components/agents/chat/useChatContentTypography";
import { PaneEmptyState } from "@/components/common/PaneEmptyState";
import { TeamNoticeText } from "@/components/team/TeamNotice";
import { t } from "@/lib/i18n";
import { draftAt, useComposerDrafts } from "@/lib/team/composerDrafts";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { writeFirst } from "@/lib/work/writeFirst";

/** A post the person's device keeps and sends again: it goes from the box,
 * as one sent does, and its conversation shows once it is in. */
const NOT_SENT = "not_sent";

/** The box for an agent that has not written to the person and shows no
 * box of its provider's (#3111): the first send opens their conversation,
 * which then stands here. A conversation is listed once a message is in it,
 * so a refused first send stays in this box, with why. */
export function WorkWriteFirst({ profile, agentId, name }: { profile: string; agentId: string; name: string }) {
	// Kept as the conversations' boxes keep theirs: it stays while another
	// row shows.
	const here = `first:${profile}\n${agentId}`;
	const { body, notice, sending } = useComposerDrafts((state) => draftAt(state, here));
	const { change, leave } = useComposerDrafts.getState();
	useEffect(() => () => leave(here), [leave, here]);
	// The size the conversation's box writes in, once it stands here.
	const { fontSize, lineHeight } = useChatContentTypography();
	const placeholder = name ? t("team.composer.placeholder", { name }) : t("team.composer.placeholderUnnamed");
	const submit = async () => {
		if (sending || !body.trim()) return;
		change(here, () => ({ sending: true, notice: undefined }));
		const outcome = await writeFirst(directConversations(), { profile, agentId }, body);
		const kept = !outcome.taken && outcome.notice.reason === NOT_SENT;
		change(here, () => ({
			sending: false,
			notice: outcome.taken ? undefined : outcome.notice,
			...(outcome.taken || kept ? { body: "" } : {}),
		}));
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
							dismiss={{ label: t("common.close"), onClick: () => change(here, () => ({ notice: undefined })) }}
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
					onValueChange: (value) => change(here, () => ({ body: value })),
				}}
				action={<ChatComposerSendButton disabled={sending || !body.trim()} />}
			/>
		</div>
	);
}
