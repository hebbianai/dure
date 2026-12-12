import { useEffect, useMemo } from "react";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamComposer } from "@/components/team/TeamComposer";
import { TeamSidePanel } from "@/components/team/TeamSidePanel";
import { TeamTimeline } from "@/components/team/TeamTimeline";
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
	const id = listed.conversation.id;
	useEffect(() => actions.show(id, root), [actions, id, root]);
	const messages = snapshot.messages.get(id);
	const milestones = snapshot.milestones.get(id);
	const rows = useMemo(
		() => timelineRows(messages ?? [], milestones ?? [], { kind: "thread", root }),
		[messages, milestones, root],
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
					rows={rows}
					granted={listed.granted}
					inThread
					onOpenThread={noThread}
					onLatestShown={onLatestShown}
				/>
				{!removed && (
					<TeamComposer
						key={`${id}:${root}`}
						conversation={id}
						granted={listed.granted}
						threadRoot={root}
						placeholder={t("team.composer.replyPlaceholder")}
					/>
				)}
			</div>
		</TeamSidePanel>
	);
}
