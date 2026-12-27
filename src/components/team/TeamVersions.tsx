import { ArrowDown } from "lucide-react";
import { useEffect, useEffectEvent, useRef, useState } from "react";
import { useLocalDayTick } from "@/components/spaces/useNowTick";
import { TeamAttachments } from "@/components/team/TeamAttachments";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamMessageContent } from "@/components/team/TeamMessageContent";
import { useWorkspaceSettings } from "@/components/team/useWorkspaceSettings";
import { Disclosure } from "@/components/ui/disclosure";
import { t } from "@/lib/i18n";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import type { EarlierVersions } from "@/lib/team/messageVersions";
import type { ConversationKey, TeamNotice, TeamPrincipal } from "@/lib/team/teamModel";
import { noticeText } from "@/lib/team/teamNotices";
import { showToast } from "@/lib/toast";
import { momentLabel } from "@/lib/ui/moment";

const NO_MENTIONS: readonly TeamPrincipal[] = [];

/** The versions sent before a message (#4573), folded on a line of their
 * own: each with its time, its words and its files. Opened, it reads the
 * ones that are before the first message held. `asked` is the message the
 * person went to: the fold opens on it. */
export function TeamVersions({
	conversation,
	versions,
	asked,
}: {
	conversation: ConversationKey;
	versions: EarlierVersions;
	asked?: number;
}) {
	const { snapshot, actions } = useTeamChannels();
	const { personalPage } = useWorkspaceSettings();
	const now = useLocalDayTick();
	const { messages } = versions;
	const [open, setOpen] = useState(false);
	const wanted = messages.some(({ seq }) => seq === asked);
	useEffect(() => {
		if (wanted) setOpen(true);
	}, [wanted]);
	const partial = versions.partial && snapshot.earlier?.has(conversation) === true;
	const failed = useEffectEvent((notice: TeamNotice) => {
		showToast(noticeText(notice, personalPage));
		if (messages.length === 0) setOpen(false);
	});
	const [pages, setPages] = useState(0);
	useEffect(() => {
		if (!open || !partial) return;
		let current = true;
		void actions.showEarlier(conversation).then((outcome) => {
			if (!current) return;
			if (!outcome.taken) failed(outcome.notice);
			else if (outcome.came) setPages((read) => read + 1);
		});
		return () => {
			current = false;
		};
		// `pages`: the page that came is followed by the one before it.
	}, [open, partial, pages, actions, conversation]);
	// Every one of them was read, and none is folded: the person is taken to
	// the last one that stays in its place, or told that they are gone.
	const none = messages.length === 0 && !partial;
	const { stays } = versions;
	useEffect(() => {
		if (!open || !none) return;
		setOpen(false);
		if (stays === undefined) showToast(t("team.message.notHere"));
		else useChannelsView.getState().goToMessage(conversation, stays);
	}, [open, none, stays, conversation]);
	const askedRef = useRef<HTMLLIElement>(null);
	useEffect(() => {
		if (open && wanted) askedRef.current?.scrollIntoView?.({ block: "nearest" });
	}, [open, wanted]);
	if (none) return null;
	return (
		<Disclosure
			size="meta"
			data-slot="team-versions"
			open={open}
			onOpenChange={setOpen}
			// The words are as large as the conversation's; the line is quieter.
			style={{ fontSize: "inherit", lineHeight: "inherit" }}
			className="max-w-[var(--prose-message-max-width,75ch)]"
			summaryClassName="w-fit rounded-sm text-meta font-normal text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50"
			label={
				partial
					? t("team.versions.some")
					: messages.length === 1
						? t("team.versions.one")
						: t("team.versions", { count: messages.length })
			}
		>
			{open && (
				<ol className="m-0 flex list-none flex-col gap-3 p-0 pt-1">
					{messages.map((version) => (
						<li key={version.seq} ref={version.seq === asked ? askedRef : undefined} className="flex min-w-0 flex-col gap-1">
							<time
								dateTime={new Date(version.createdAtMs).toISOString()}
								className="text-meta text-muted-foreground tabular-nums"
							>
								{momentLabel(version.createdAtMs, now)}
							</time>
							<TeamMessageContent body={version.body} mentions={NO_MENTIONS} viewer={snapshot.viewer} />
							<TeamAttachments conversation={conversation} message={version} />
						</li>
					))}
				</ol>
			)}
		</Disclosure>
	);
}

/** Under an earlier version that stays because the person answered it: the
 * way to the newest one. */
export function TeamNewerVersion({ conversation, seq }: { conversation: ConversationKey; seq: number }) {
	return (
		<button
			type="button"
			data-slot="team-newer-version"
			onClick={() => useChannelsView.getState().goToMessage(conversation, seq)}
			className="flex w-fit items-center gap-1.5 rounded-sm text-left text-meta text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50"
		>
			<ArrowDown aria-hidden="true" className="size-3 shrink-0" />
			{t("team.versions.newer")}
		</button>
	);
}
