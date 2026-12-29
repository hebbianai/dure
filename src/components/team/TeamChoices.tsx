import { type ReactNode, useEffect, useRef, useState } from "react";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import { draftAt, draftPlace, useComposerDrafts } from "@/lib/team/composerDrafts";
import { settlePost } from "@/lib/team/composerSend";
import { type ConversationKey, conversationOf, type TeamNotice } from "@/lib/team/teamModel";
import { cn } from "@/lib/utils";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";

export function ChoiceGroup({ label, children }: { label: string; children: ReactNode }) {
	return (
		<div role="group" aria-label={label} className="flex flex-wrap gap-1.5">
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
	const [busy, setBusy] = useState(false);
	const [sent, setSent] = useState(false);
	const [notice, setNotice] = useState<TeamNotice>();
	const pressed = useRef(false);
	const place = draftPlace(conversation);
	const sending = useComposerDrafts((state) => draftAt(state, place).sending);
	// A typed post can finish before the watch brings it. A refusal leaves
	// a notice in the box. A file added during the send can stay either way.
	useEffect(
		() => useComposerDrafts.subscribe((now, before) => {
			if (!draftAt(before, place).sending) return;
			const draft = draftAt(now, place);
			if (!draft.sending && !draft.notice) setSent(true);
		}),
		[place],
	);

	if (sent || sending) return null;
	const send = async (body: string) => {
		if (pressed.current) return;
		pressed.current = true;
		setBusy(true);
		setNotice(undefined);
		useWorkConversationStore.getState().requestComposer(conversationOf(conversation));
		const outcome = await settlePost(() =>
			actions.post(conversation, { body, answers: seq, mentions: [], files: [] }),
		);
		if (outcome.taken || outcome.kept) {
			setSent(true);
			return;
		}
		pressed.current = false;
		setBusy(false);
		setNotice(outcome.notice);
	};
	return (
		<>
			<ChoiceGroup label={t("team.message.suggestedReplies")}>
				{choices.map((choice) => (
					<ChoiceButton key={choice} disabled={busy} onClick={() => void send(choice)}>
						{choice}
					</ChoiceButton>
				))}
			</ChoiceGroup>
			{notice && <TeamInlineNotice notice={notice} />}
		</>
	);
}
