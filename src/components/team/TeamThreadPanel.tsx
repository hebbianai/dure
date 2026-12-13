import { useEffect, useMemo } from "react";
import { CHAT_COMPOSER_INSET } from "@/components/agents/chat/ChatComposerShell";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamComposer } from "@/components/team/TeamComposer";
import { TeamSidePanel } from "@/components/team/TeamSidePanel";
import { TeamTimeline } from "@/components/team/TeamTimeline";
import { TeamUnsettledPosts } from "@/components/team/TeamUnsent";
import { t } from "@/lib/i18n";
import type { TeamListedConversation } from "@/lib/team/teamModel";
import { timelineRows } from "@/lib/team/timelineRows";

const noThread = () => {};

/** The replies to one message, beside the conversation: the message, every
 * reply and the milestones of the agents working on it, then a composer
 * that answers in this thread, unless the host says the message was
 * removed: nothing of it is left to answer. */
export function TeamThreadPanel({
	listed,
	title,
	root,
	onClose,
	onLatestShown,
}: {
	listed: TeamListedConversation;
	title: string;
	root: number;
	onClose(): void;
	/** Told whether the newest reply is on screen. */
	onLatestShown?: (shown: boolean) => void;
}) {
	const { snapshot, actions } = useTeamChannels();
	const { key } = listed;
	useEffect(() => actions.show(key, root), [actions, key, root]);
	const messages = snapshot.messages.get(key);
	const milestones = snapshot.milestones.get(key);
	const missing = snapshot.missing?.get(key)?.find((each) => each.thread === root)?.seq;
	const rows = useMemo(
		() => timelineRows(messages ?? [], milestones ?? [], { kind: "thread", root }, missing),
		[messages, milestones, root, missing],
	);
	const removed = messages?.some((message) => message.seq === root && message.shownAs === "removed");
	return (
		<TeamSidePanel
			title={t("team.thread.title")}
			backLabel={t("team.panel.back", { name: title })}
			onClose={onClose}
		>
			<div className="@container/chat flex min-h-0 flex-1 flex-col">
				<TeamTimeline
					conversation={key}
					rows={rows}
					granted={listed.granted}
					inThread
					onOpenThread={noThread}
					onLatestShown={onLatestShown}
				/>
				{removed ? (
					// Nothing is answered here any more, but what the person wrote
					// and is not out stays theirs.
					<div className={CHAT_COMPOSER_INSET}>
						<TeamUnsettledPosts conversation={key} threadRoot={root} onGone={() => {}} />
					</div>
				) : (
					<TeamComposer
						key={`${key}:${root}`}
						conversation={key}
						granted={listed.granted}
						threadRoot={root}
						placeholder={t("team.composer.replyPlaceholder")}
					/>
				)}
			</div>
		</TeamSidePanel>
	);
}
