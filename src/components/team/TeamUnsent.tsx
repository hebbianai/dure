import { CircleDashed, TriangleAlert, X } from "lucide-react";
import { useState } from "react";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamInlineNotice, TeamNoticeText } from "@/components/team/TeamNotice";
import { usePlaceNotice } from "@/components/team/useChannelsSelection";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/icon-button";
import { t } from "@/lib/i18n";
import type { ConversationKey, TeamNotice, TeamRefusedChange, TeamUnsent } from "@/lib/team/teamModel";
import { copyTextToClipboard } from "@/lib/platform/clipboardWrite";
import { settle } from "@/lib/team/teamNotices";
import { cn } from "@/lib/utils";

/** "Try again" for one change: it goes exactly as it went, never discarded. */
function TryAgain({ conversation, message }: { conversation: ConversationKey; message: string }) {
	const { actions } = useTeamChannels();
	const [busy, setBusy] = useState(false);
	const [refused, setRefused] = useState<TeamNotice>();
	// Its words go to whoever may read the conversation now: the person
	// opens the composer first.
	if (usePlaceNotice(conversation) === "closed") return null;
	return (
		<>
			<Button
				type="button"
				size="xs"
				variant="attention"
				disabled={busy}
				onClick={async () => {
					setBusy(true);
					const outcome = await settle(() => actions.tryAgain(conversation, message));
					setBusy(false);
					// Still not answered, or refused for good: the line here says it.
					setRefused(outcome.taken || outcome.notice.reason === "not_sent" ? undefined : outcome.notice);
				}}
			>
				{t("team.unsent.tryAgain")}
			</Button>
			{refused && <TeamInlineNotice notice={refused} />}
		</>
	);
}

/** Under one's own message: an edit or deletion of it the host has not
 * answered. Other changes go on; only this message's wait for it. */
export function TeamUnsentChangeLine({
	conversation,
	kept,
}: {
	conversation: ConversationKey;
	kept: TeamUnsent;
}) {
	return (
		<div data-slot="team-unsent" className="flex flex-wrap items-center gap-x-2 gap-y-1 text-meta text-muted-foreground">
			<span className="flex items-center gap-1.5">
				<CircleDashed aria-hidden="true" className="size-3 shrink-0" />
				{t(kept.change === "delete" ? "team.unsent.delete" : "team.unsent.edit")}
			</span>
			<TryAgain conversation={conversation} message={kept.message} />
		</div>
	);
}

/** Above the composer: the person's posts here the host has not answered,
 * each with its words and the way to send it again. */
export function TeamUnsentPosts({
	conversation,
	kept,
}: {
	conversation: ConversationKey;
	kept: readonly TeamUnsent[];
}) {
	if (kept.length === 0) return null;
	return (
		<ul className="m-0 mb-1.5 flex list-none flex-col gap-1 px-2">
			{kept.map((post) => (
				<li
					key={post.message}
					data-slot="team-unsent"
					className="flex min-w-0 items-baseline gap-2 text-meta text-muted-foreground"
				>
					<CircleDashed aria-hidden="true" className="size-3 shrink-0 translate-y-0.5" />
					<span className="shrink-0">{t("team.unsent.post")}</span>
					{/* Its only copy here: cut short, but always there to be selected
					    and copied whole. */}
					<span data-selectable className="line-clamp-2 min-w-0 flex-1 wrap-anywhere text-foreground">
						{post.body}
					</span>
					<TryAgain conversation={conversation} message={post.message} />
				</li>
			))}
		</ul>
	);
}

/** What the host refused of the person's changes after they were kept: why,
 * with its words, until they take them back or close it. Nothing of it is
 * kept elsewhere. */
export function TeamRefusedChanges({
	conversation,
	refused,
	className,
	onEdit,
}: {
	conversation: ConversationKey;
	refused: readonly TeamRefusedChange[];
	className?: string;
	/** Puts a post's words back in the composer. Where there is none to write
	 * in, they can be copied, since closing lets go of them for good. */
	onEdit?: (change: TeamRefusedChange) => void;
}) {
	const { actions } = useTeamChannels();
	if (refused.length === 0) return null;
	return (
		<ul className={cn("m-0 flex list-none flex-col gap-1 p-0", className)}>
			{refused.map((change) => (
				<li key={change.message} data-slot="team-refused" className="flex min-w-0 items-baseline gap-2 text-meta">
					<TriangleAlert aria-hidden="true" className="size-3 shrink-0 translate-y-0.5 text-status-warn" />
					<div className="min-w-0 flex-1">
						<p role="status" className="m-0 text-status-warn">
							{t("team.unsent.refused")} <TeamNoticeText notice={change.notice} />
						</p>
						{change.body && (
							<p data-selectable className="m-0 line-clamp-3 wrap-anywhere whitespace-pre-wrap text-foreground">
								{change.body}
							</p>
						)}
					</div>
					{onEdit ? (
						<Button type="button" size="xs" variant="attention" onClick={() => onEdit(change)}>
							{t("team.message.edit")}
						</Button>
					) : (
						change.body && (
							<Button
								type="button"
								size="xs"
								variant="attention"
								onClick={() => void copyTextToClipboard(change.body ?? "")}
							>
								{t("common.copy")}
							</Button>
						)
					)}
					<IconButton
						title={t("common.close")}
						className="translate-y-0.5"
						onClick={() => actions.closeRefused(conversation, change.message)}
					>
						<X aria-hidden="true" />
					</IconButton>
				</li>
			))}
		</ul>
	);
}
