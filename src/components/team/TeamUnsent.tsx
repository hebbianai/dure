import { CircleDashed, TriangleAlert, X } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamInlineNotice, TeamNoticeText } from "@/components/team/TeamNotice";
import { usePlaceNotice } from "@/components/team/useChannelsSelection";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/icon-button";
import { t } from "@/lib/i18n";
import { copyTextToClipboard } from "@/lib/platform/clipboardWrite";
import type { ConversationKey, TeamNotice, TeamRefusedChange, TeamUnsent } from "@/lib/team/teamModel";
import { settle } from "@/lib/team/teamNotices";
import { cn } from "@/lib/utils";

const focusIsNowhere = () => !document.activeElement || document.activeElement === document.body;

/** The words of a change: their only copy on screen, so cut short, but always
 * there to be selected and copied whole. */
function Words({ id, className, children }: { id: string; className?: string; children: string }) {
	return (
		<span
			id={id}
			data-selectable
			className={cn("line-clamp-2 min-w-0 wrap-anywhere whitespace-pre-wrap text-foreground", className)}
		>
			{children}
		</span>
	);
}

/** "Try again" for one change: it goes exactly as it went, never discarded. */
function TryAgain({
	conversation,
	message,
	words,
	onGone,
}: {
	conversation: ConversationKey;
	message: string;
	/** The id of the words it sends. */
	words?: string;
	/** The line is gone, and the focus that was on it. */
	onGone(): void;
}) {
	const { actions } = useTeamChannels();
	const [busy, setBusy] = useState(false);
	const [refused, setRefused] = useState<TeamNotice>();
	const button = useRef<HTMLButtonElement>(null);
	// Still here, it can be pressed again: being busy took its focus.
	const pressed = useRef(false);
	useEffect(() => {
		if (busy || !pressed.current) return;
		pressed.current = false;
		if (focusIsNowhere()) button.current?.focus();
	}, [busy]);
	// Its words go to whoever may read the conversation now: the person
	// opens the composer first.
	if (usePlaceNotice(conversation) === "closed") return null;
	return (
		<>
			<Button
				ref={button}
				type="button"
				size="xs"
				variant="attention"
				aria-describedby={words}
				disabled={busy}
				onClick={async () => {
					pressed.current = true;
					setBusy(true);
					const outcome = await settle(() => actions.tryAgain(conversation, message));
					if (!button.current && focusIsNowhere()) onGone();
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
	onGone,
}: {
	conversation: ConversationKey;
	kept: TeamUnsent;
	onGone(): void;
}) {
	const words = useId();
	return (
		<div data-slot="team-unsent" className="flex min-w-0 items-baseline gap-x-2 text-meta text-muted-foreground">
			<CircleDashed aria-hidden="true" className="size-3 shrink-0 translate-y-0.5" />
			<div className="flex min-w-0 flex-col">
				<span role="status">{t(kept.change === "delete" ? "team.unsent.delete" : "team.unsent.edit")}</span>
				{kept.body && <Words id={words}>{kept.body}</Words>}
			</div>
			<TryAgain conversation={conversation} message={kept.message} words={kept.body ? words : undefined} onGone={onGone} />
		</div>
	);
}

/** The person's posts in a conversation or a thread that are not out: those
 * the host has not answered, each with its words and the way to send it
 * again, and those it refused since. Above the composer, or in its place
 * where there is none. */
export function TeamUnsettledPosts({
	conversation,
	threadRoot,
	busy,
	onEdit,
	onGone,
}: {
	conversation: ConversationKey;
	threadRoot?: number;
	/** Nothing is taken back now. */
	busy?: boolean;
	/** Puts a refused post's words back in the composer. */
	onEdit?: (change: TeamRefusedChange) => void;
	onGone(): void;
}) {
	const { snapshot } = useTeamChannels();
	const id = useId();
	const here = (each: TeamUnsent) => each.change === "post" && each.thread === threadRoot;
	const kept = (snapshot.unsent?.get(conversation) ?? []).filter(here);
	const refused = (snapshot.refused?.get(conversation) ?? []).filter(here);
	return (
		<>
			<TeamRefusedChanges
				conversation={conversation}
				refused={refused}
				className="mb-1.5 px-2"
				busy={busy}
				onEdit={onEdit}
				onGone={onGone}
			/>
			{kept.length > 0 && (
				<ul className="m-0 mb-1.5 flex list-none flex-col gap-1 px-2">
					{kept.map((post) => (
						<li
							key={post.message}
							data-slot="team-unsent"
							className="flex min-w-0 items-baseline gap-2 text-meta text-muted-foreground"
						>
							<CircleDashed aria-hidden="true" className="size-3 shrink-0 translate-y-0.5" />
							<span role="status" className="shrink-0">
								{t("team.unsent.post")}
							</span>
							<Words id={`${id}${post.message}`} className="flex-1">
								{post.body ?? ""}
							</Words>
							<TryAgain
								conversation={conversation}
								message={post.message}
								words={`${id}${post.message}`}
								onGone={onGone}
							/>
						</li>
					))}
				</ul>
			)}
		</>
	);
}

/** What wasn't done: the message an edit or a deletion is about stays sent. */
const NOT_DONE = {
	post: "team.unsent.refused",
	edit: "team.unsent.refusedEdit",
	delete: "team.unsent.refusedDelete",
} as const;

/** What the host refused of the person's changes after they were kept: why,
 * with its words, until they take them back or close it. Nothing of it is
 * kept elsewhere. */
export function TeamRefusedChanges({
	conversation,
	refused,
	className,
	busy,
	onEdit,
	onGone,
}: {
	conversation: ConversationKey;
	refused: readonly TeamRefusedChange[];
	className?: string;
	busy?: boolean;
	/** Puts a post's words back in the composer. Where there is none to write
	 * in, they can be copied, since closing lets go of them for good. */
	onEdit?: (change: TeamRefusedChange) => void;
	/** A line was closed, and had the focus. */
	onGone(): void;
}) {
	const { actions } = useTeamChannels();
	const id = useId();
	if (refused.length === 0) return null;
	return (
		<ul className={cn("m-0 flex list-none flex-col gap-1 p-0", className)}>
			{refused.map((change) => {
				const words = change.body ? `${id}${change.id}` : undefined;
				return (
					<li key={change.id} data-slot="team-refused" className="flex min-w-0 items-baseline gap-2 text-meta">
						<TriangleAlert aria-hidden="true" className="size-3 shrink-0 translate-y-0.5 text-status-warn" />
						<div className="flex min-w-0 flex-1 flex-col">
							<p role="status" className="m-0 text-status-warn">
								{t(NOT_DONE[change.change])} <TeamNoticeText notice={change.notice} />
							</p>
							{words && (
								<Words id={words} className="line-clamp-3">
									{change.body ?? ""}
								</Words>
							)}
						</div>
						{onEdit ? (
							<Button
								type="button"
								size="xs"
								variant="attention"
								aria-describedby={words}
								disabled={busy}
								onClick={() => onEdit(change)}
							>
								{t("team.message.edit")}
							</Button>
						) : (
							words && (
								<Button
									type="button"
									size="xs"
									variant="attention"
									aria-describedby={words}
									onClick={() => void copyTextToClipboard(change.body ?? "")}
								>
									{t("common.copy")}
								</Button>
							)
						)}
						<IconButton
							title={t("common.close")}
							aria-describedby={words}
							className="translate-y-0.5"
							onClick={() => {
								actions.closeRefused(conversation, change.id);
								onGone();
							}}
						>
							<X aria-hidden="true" />
						</IconButton>
					</li>
				);
			})}
		</ul>
	);
}
