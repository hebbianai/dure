import { type ReactNode, useEffect } from "react";
import { useHeldAnswers } from "@/components/common/useHeldAnswers";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import { draftAt, draftPlace, useComposerDrafts } from "@/lib/team/composerDrafts";
import { settlePost } from "@/lib/team/composerSend";
import { holdReply, usePressedReplies } from "@/lib/team/suggestedReplies";
import { type ConversationKey, conversationOf } from "@/lib/team/teamModel";
import { cn } from "@/lib/utils";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";

/** One press can send an answer for good, so choices that are new or have
 * changed take none yet, as on the request cards. `offered` names them. */
export function ChoiceGroup({ label, offered, children }: { label: string; offered: unknown; children: ReactNode }) {
	const { answers, pressHandlers } = useHeldAnswers(undefined, offered);
	return (
		<div
			role="group"
			aria-label={label}
			className="flex flex-wrap gap-1.5"
			{...pressHandlers}
			onClickCapture={(click) => {
				if (!answers(click)) click.stopPropagation();
			}}
		>
			{children}
		</div>
	);
}

/** Only a question card has a selection to show. A suggested reply is an ordinary button. */
export function ChoiceButton({ pressed, disabled, title, onClick, children }: {
	pressed?: boolean;
	disabled: boolean;
	title?: string;
	onClick(): void;
	children: ReactNode;
}) {
	return (
		<Button
			type="button"
			size="xs"
			wrap
			variant="outline"
			aria-pressed={pressed}
			disabled={disabled}
			title={title}
			className={cn(
				"text-[length:inherit] leading-[inherit] font-normal disabled:opacity-100 aria-disabled:opacity-100",
				pressed && "border-foreground/40 bg-glass-tint-selected text-foreground dark:border-foreground/40 dark:bg-glass-tint-selected",
				!pressed && disabled && "text-muted-foreground",
			)}
			onClick={onClick}
		>
			{children}
		</Button>
	);
}

export function SuggestedReplies({ conversation, seq, choices }: {
	conversation: ConversationKey;
	seq: number;
	choices: readonly string[];
}) {
	const { actions } = useTeamChannels();
	const held = () => {
		const reply = usePressedReplies.getState().pressed.get(conversation);
		return reply?.seq === seq ? reply : undefined;
	};
	const pressed = usePressedReplies(held);
	const place = draftPlace(conversation);
	const sending = useComposerDrafts((state) => draftAt(state, place).sending);
	// A typed post can finish before the watch brings it. A refusal leaves
	// a notice in the box. A file added during the send can stay either way.
	useEffect(
		() => useComposerDrafts.subscribe((now, before) => {
			if (!draftAt(before, place).sending) return;
			const draft = draftAt(now, place);
			if (!draft.sending && !draft.notice) holdReply(conversation, { seq, state: "sent" });
		}),
		[conversation, place, seq],
	);

	if (pressed?.state === "sent" || sending) return null;
	const send = async (body: string) => {
		if (held()?.state === "sending") return;
		holdReply(conversation, { seq, state: "sending" });
		useWorkConversationStore.getState().requestComposer(conversationOf(conversation));
		const outcome = await settlePost(() =>
			actions.post(conversation, { body, answers: seq, mentions: [], files: [] }),
		);
		// A later message may have brought replies of its own by now.
		if (!held()) return;
		const gone = outcome.taken || outcome.kept;
		holdReply(conversation, { seq, state: gone ? "sent" : "refused", notice: outcome.notice });
	};
	return (
		<>
			<ChoiceGroup label={t("team.message.suggestedReplies")} offered={[seq, choices]}>
				{choices.map((choice) => (
					<ChoiceButton key={choice} disabled={pressed?.state === "sending"} onClick={() => void send(choice)}>
						{choice}
					</ChoiceButton>
				))}
			</ChoiceGroup>
			{pressed?.notice && <TeamInlineNotice notice={pressed.notice} />}
		</>
	);
}
