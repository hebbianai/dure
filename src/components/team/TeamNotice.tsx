import { useOptionalTeamChannels } from "@/components/team/TeamChannelsContext";
import { CircleCheck, TriangleAlert } from "lucide-react";
import { t, tAround } from "@/lib/i18n";
import type { TeamNotice } from "@/lib/team/teamModel";
import { NOTICE_LINKS, noticeDestination, noticeKey, noticeSaysDone } from "@/lib/team/teamNotices";
import { momentLabel } from "@/lib/ui/moment";
import { cn } from "@/lib/utils";

/** What the host said about a request, in words, and until when. */
export function TeamNoticeText({
	notice,
	onOpenPage,
}: {
	notice: TeamNotice;
	/** Opens a Settings page the notice names, where it can. */
	onOpenPage?: (page: "mobile") => void;
}) {
	const destination = noticeDestination(useOptionalTeamChannels()?.snapshot.organizations);
	const linked = onOpenPage && NOTICE_LINKS.get(notice.reason);
	if (linked) {
		// The page's name stays where the sentence puts it, in every language.
		const [before, after] = tAround(linked.key, "link");
		return (
			<>
				{before}
				<button
					type="button"
					className="cursor-pointer underline underline-offset-2"
					onClick={() => onOpenPage(linked.page)}
				>
					{t(linked.link)}
				</button>
				{after}
			</>
		);
	}
	return (
		<>
			{t(noticeKey(notice.reason, destination), { count: notice.count ?? 0 })}
			{notice.untilMs !== undefined && (
				<span className="ml-1.5 text-[0.9em] tabular-nums">
					{t("team.notDelivered.until", { time: momentLabel(notice.untilMs, Date.now()) })}
				</span>
			)}
		</>
	);
}

/** A notice in place, under what it is about: one quiet line in the
 * attention tone, announced without taking focus. One that says what was
 * asked is already so is told in the plain tone. */
export function TeamInlineNotice({
	notice,
	onOpenPage,
}: {
	notice: TeamNotice;
	onOpenPage?: (page: "mobile") => void;
}) {
	const done = noticeSaysDone(notice.reason);
	const Glyph = done ? CircleCheck : TriangleAlert;
	return (
		<p
			role="status"
			data-slot="team-notice"
			className={cn(
				"m-0 flex items-baseline gap-1.5 text-meta",
				done ? "text-muted-foreground" : "text-status-warn",
			)}
		>
			<Glyph aria-hidden="true" className="size-3 shrink-0 translate-y-0.5" />
			<span>
				<TeamNoticeText notice={notice} onOpenPage={onOpenPage} />
			</span>
		</p>
	);
}
