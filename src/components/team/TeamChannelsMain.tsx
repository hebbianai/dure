import { Hash, Lock, Users } from "lucide-react";
import { useCallback, useMemo } from "react";
import { activityLabel } from "@/components/agents/StatusBits";
import { useChatContentTypography } from "@/components/agents/chat/useChatContentTypography";
import { PaneEmptyState } from "@/components/common/PaneEmptyState";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamComposer } from "@/components/team/TeamComposer";
import { TeamMemberList } from "@/components/team/TeamMemberList";
import { TeamAvatar } from "@/components/team/TeamAvatar";
import { PANEL_REPLACES_CONVERSATION } from "@/components/team/TeamSidePanel";
import { TeamThreadPanel } from "@/components/team/TeamThreadPanel";
import { TeamTimeline } from "@/components/team/TeamTimeline";
import { useChannelsSelection, useReadingMark } from "@/components/team/useChannelsSelection";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import { teamPrincipalLine } from "@/lib/team/principalLine";
import {
	conversationTitle,
	dmPartner,
	type TeamListedConversation,
} from "@/lib/team/teamModel";
import { agentDisplayState } from "@/lib/team/teamNotices";
import { timelineRows } from "@/lib/team/timelineRows";
import { cn } from "@/lib/utils";

function ConversationHeader({
	listed,
	membersOpen,
	onToggleMembers,
}: {
	listed: TeamListedConversation;
	membersOpen: boolean;
	onToggleMembers(): void;
}) {
	const { snapshot } = useTeamChannels();
	const { conversation } = listed;
	const partner = dmPartner(snapshot, conversation);
	const members = snapshot.members[conversation.id]?.length ?? 0;
	const Glyph = conversation.visibility === "private" ? Lock : Hash;
	const detail =
		partner?.kind === "agent"
			? [teamPrincipalLine(snapshot, partner), activityLabel(agentDisplayState(partner.state))]
					.filter(Boolean)
					.join(" · ")
			: undefined;
	return (
		<header className="flex h-10 shrink-0 items-center gap-1.5 pr-2 pl-4">
			{conversation.kind === "dm" ? (
				<TeamAvatar principal={partner} size={16} />
			) : (
				<Glyph aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />
			)}
			<h1 className="m-0 min-w-0 truncate text-xs font-medium text-foreground">
				{conversationTitle(snapshot, conversation)}
			</h1>
			{detail && <span className="min-w-0 truncate text-meta text-muted-foreground">{detail}</span>}
			{conversation.kind === "channel" && (
				<button
					type="button"
					aria-pressed={membersOpen}
					aria-label={t("team.members.show", { count: members })}
					className={cn(
						"ml-auto flex h-7 shrink-0 items-center gap-1 rounded-md px-2 text-meta outline-none focus-visible:ring-2 focus-visible:ring-ring/50",
						membersOpen
							? "bg-glass-tint-selected text-foreground"
							: "text-muted-foreground hover:bg-glass-tint-hover hover:text-foreground",
					)}
					onClick={onToggleMembers}
				>
					<Users aria-hidden="true" className="size-3.5" />
					<span className="tabular-nums">{members}</span>
				</button>
			)}
		</header>
	);
}

function Conversation({ listed }: { listed: TeamListedConversation }) {
	const { snapshot } = useTeamChannels();
	const { panel, openPanel } = useChannelsSelection();
	const { fontSize, lineHeight } = useChatContentTypography();
	const { conversation } = listed;
	const readMark = useReadingMark(listed);
	const messages = snapshot.messages[conversation.id];
	const milestones = snapshot.milestones[conversation.id];
	const rows = useMemo(
		() =>
			timelineRows(messages ?? [], milestones ?? [], {
				kind: "conversation",
				lastReadSeq: readMark,
				viewer: snapshot.viewer,
			}),
		[messages, milestones, readMark, snapshot.viewer],
	);
	const openThread = useCallback(
		(root: number) => openPanel({ kind: "thread", root }),
		[openPanel],
	);
	const title = conversationTitle(snapshot, conversation);
	const shownTitle = conversation.kind === "channel" ? `#${title}` : title;
	return (
		<div
			className="@container/channels relative flex h-full min-h-0 min-w-0 flex-1"
			style={{ fontSize, lineHeight }}
		>
			<section
				aria-label={shownTitle}
				className={cn(
					"@container/chat flex min-w-0 flex-1 flex-col",
					panel && PANEL_REPLACES_CONVERSATION,
				)}
			>
				<ConversationHeader
					listed={listed}
					membersOpen={panel?.kind === "members"}
					onToggleMembers={() =>
						openPanel(panel?.kind === "members" ? null : { kind: "members" })
					}
				/>
				{rows.length === 0 ? (
					<PaneEmptyState
						title={t("team.conversation.empty", { name: shownTitle })}
						description={t("team.conversation.emptyHint")}
					/>
				) : (
					<TeamTimeline
						rows={rows}
						granted={listed.granted}
						inThread={false}
						onOpenThread={openThread}
					/>
				)}
				<TeamComposer
					key={conversation.id}
					conversation={conversation.id}
					granted={listed.granted}
					placeholder={t("team.composer.placeholder", { name: shownTitle })}
				/>
			</section>
			{panel?.kind === "thread" && (
				<TeamThreadPanel
					key={panel.root}
					listed={listed}
					title={shownTitle}
					root={panel.root}
					onClose={() => openPanel(null)}
				/>
			)}
			{panel?.kind === "members" && (
				<TeamMemberList
					conversation={conversation.id}
					title={shownTitle}
					onClose={() => openPanel(null)}
				/>
			)}
		</div>
	);
}

/** The Channels view's main area: the selected conversation with its
 * timeline and composer, and the thread or member list beside it; or, in
 * an organization with no conversations yet, the way to start one. */
export function TeamChannelsMain() {
	const { actions } = useTeamChannels();
	const { organization, selected, select } = useChannelsSelection();
	if (!selected) {
		return (
			<PaneEmptyState
				title={t("team.empty.title")}
				description={t("team.empty.description")}
				action={
					organization && (
						<Button
							type="button"
							size="sm"
							variant="outline"
							className="w-full"
							onClick={() =>
								void actions.createChannel(organization.id).then((id) => id && select(id))
							}
						>
							{t("team.sidebar.createChannel")}
						</Button>
					)
				}
			/>
		);
	}
	return <Conversation key={selected.conversation.id} listed={selected} />;
}
