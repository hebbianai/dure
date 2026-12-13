import { Hash, Lock, Users } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { activityLabel } from "@/components/agents/StatusBits";
import { useChatContentTypography } from "@/components/agents/chat/useChatContentTypography";
import { PaneEmptyState } from "@/components/common/PaneEmptyState";
import { useElementShown } from "@/components/common/useElementShown";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamComposer } from "@/components/team/TeamComposer";
import { TeamMemoryNotice } from "@/components/team/TeamMemoryNotice";
import { TeamMemberList } from "@/components/team/TeamMemberList";
import { TeamName } from "@/components/team/TeamName";
import { TeamAvatar } from "@/components/team/TeamAvatar";
import { PANEL_REPLACES_CONVERSATION } from "@/components/team/TeamSidePanel";
import { TeamThreadPanel } from "@/components/team/TeamThreadPanel";
import { TeamTimeline } from "@/components/team/TeamTimeline";
import { useChannelsSelection, useReadingMark } from "@/components/team/useChannelsSelection";
import { useTellChatView } from "@/components/team/useTellChatView";
import { Button } from "@/components/ui/button";
import { ToolbarControl } from "@/components/ui/toolbar-control";
import { t } from "@/lib/i18n";
import { organizationControls } from "@/lib/team/grantedControls";
import { membersShown } from "@/lib/team/memberTree";
import { nameInWords, teamPrincipalLine } from "@/lib/team/principalLine";
import {
	conversationTitle,
	dmPartner,
	type TeamListedConversation,
} from "@/lib/team/teamModel";
import type { ChannelsPanel } from "@/lib/team/channelsViewStore";
import { agentDisplayState } from "@/lib/team/teamNotices";
import { timelineRows } from "@/lib/team/timelineRows";
import { workspaceLabel } from "@/lib/team/workspaceLabel";
import { cn } from "@/lib/utils";

function ConversationHeader({
	listed,
	membersOpen,
	onToggleMembers,
}: {
	listed: TeamListedConversation;
	membersOpen: boolean;
	onToggleMembers(opener: HTMLElement): void;
}) {
	const { snapshot } = useTeamChannels();
	const { conversation } = listed;
	const partner = dmPartner(snapshot, conversation);
	// The members the list shows, and "+" while there are more: "50+". No
	// number until they and the people who say their names are read.
	const shown = membersShown(snapshot, conversation.id);
	const members = shown && `${shown.count}${shown.more ? "+" : ""}`;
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
				<TeamName name={conversationTitle(snapshot, conversation)} />
			</h1>
			{detail && <span className="min-w-0 truncate text-meta text-muted-foreground">{detail}</span>}
			{conversation.kind === "channel" && (
				<ToolbarControl
					label={members ? t("team.members.show", { count: members }) : t("team.members.title")}
					icon={<Users aria-hidden="true" className="size-3.5" />}
					status={members && <span className="tabular-nums">{members}</span>}
					aria-pressed={membersOpen}
					className={cn("ml-auto text-meta", membersOpen && "bg-glass-tint-selected text-foreground")}
					onClick={(event) => onToggleMembers(event.currentTarget)}
				/>
			)}
		</header>
	);
}

function Conversation({ listed }: { listed: TeamListedConversation }) {
	const { snapshot, actions } = useTeamChannels();
	const { organization, panel, openPanel } = useChannelsSelection();
	// The control that opened the side panel, where focus returns when it
	// closes: the conversation may have been hidden behind it meanwhile.
	const opener = useRef<HTMLElement | null>(null);
	const returnFocus = useRef(false);
	const open = useCallback(
		(next: ChannelsPanel, from: HTMLElement) => {
			opener.current = from;
			openPanel(next);
		},
		[openPanel],
	);
	const close = useCallback(() => {
		returnFocus.current = true;
		openPanel(null);
	}, [openPanel]);
	useEffect(() => {
		if (panel || !returnFocus.current) return;
		returnFocus.current = false;
		if (opener.current?.isConnected) opener.current.focus();
	}, [panel]);
	const { fontSize, lineHeight } = useChatContentTypography();
	const { conversation } = listed;
	const readMark = useReadingMark(listed);
	// Whether the newest message, and the open thread's newest reply, are on
	// screen: a person scrolled up to older ones is not looking at a new one,
	// nor is one whose side panel took the conversation's place.
	const [latest, setLatest] = useState(true);
	const [threadLatest, setThreadLatest] = useState(true);
	const section = useRef<HTMLElement>(null);
	const conversationShown = useElementShown(section);
	const thread = panel?.kind === "thread" ? panel.root : undefined;
	useTellChatView(
		organization
			? {
					organization: organization.id,
					conversation: conversation.id,
					latest: latest && conversationShown,
					...(thread === undefined ? {} : { thread: { root: thread, latest: threadLatest } }),
				}
			: null,
	);
	useEffect(() => actions.show(conversation.id), [actions, conversation.id]);
	const messages = snapshot.messages.get(conversation.id);
	const milestones = snapshot.milestones.get(conversation.id);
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
		(root: number, from: HTMLElement) => open({ kind: "thread", root }, from),
		[open],
	);
	const known = conversationTitle(snapshot, conversation);
	const title = nameInWords(known);
	const shownTitle = conversation.kind === "channel" ? `#${title}` : title;
	return (
		<div
			className="@container/channels relative flex h-full min-h-0 min-w-0 flex-1"
			style={{ fontSize, lineHeight }}
		>
			<section
				ref={section}
				aria-label={shownTitle}
				className={cn(
					"@container/chat flex min-w-0 flex-1 flex-col",
					panel && PANEL_REPLACES_CONVERSATION,
				)}
			>
				<ConversationHeader
					listed={listed}
					membersOpen={panel?.kind === "members"}
					onToggleMembers={(from) =>
						panel?.kind === "members" ? close() : open({ kind: "members" }, from)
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
						onLatestShown={setLatest}
					/>
				)}
				<TeamComposer
					key={conversation.id}
					conversation={conversation.id}
					granted={listed.granted}
					placeholder={
						known === undefined
							? t("team.composer.placeholderUnnamed")
							: t("team.composer.placeholder", { name: shownTitle })
					}
				/>
			</section>
			{panel?.kind === "thread" && (
				<TeamThreadPanel
					key={panel.root}
					listed={listed}
					title={shownTitle}
					root={panel.root}
					onClose={close}
					onLatestShown={setThreadLatest}
				/>
			)}
			{panel?.kind === "members" && (
				<TeamMemberList
					conversation={conversation.id}
					title={shownTitle}
					onClose={close}
				/>
			)}
		</div>
	);
}

/** The Channels view's main area: the selected conversation with its
 * timeline and composer, and the thread or member list beside it; or, in
 * an organization with no conversations yet, the way to start one. */
export function TeamChannelsMain() {
	const { organization } = useChannelsSelection();
	const broken = organization?.memoryBroken;
	// The one line about this app's own record heads whatever shows. The
	// tree stays the same with or without it, so a reset keeps the draft,
	// the scroll and the open thread.
	return (
		<div className="flex h-full min-h-0 min-w-0 flex-1 flex-col">
			{organization && broken && (
				<TeamMemoryNotice
					organization={organization.id}
					name={workspaceLabel(organization)}
					prompt={broken.prompt}
				/>
			)}
			<div className="flex min-h-0 min-w-0 flex-1">
				<ChannelsMainContent />
			</div>
		</div>
	);
}

function ChannelsMainContent() {
	const { organization, selected, setCreatingChannel } = useChannelsSelection();
	const may = organizationControls(organization?.granted ?? []);
	if (!selected) {
		return (
			<PaneEmptyState
				title={t("team.empty.title")}
				description={t("team.empty.description")}
				action={
					may.createChannel && (
						<Button
							type="button"
							size="sm"
							variant="outline"
							className="w-full"
							onClick={() => setCreatingChannel(true)}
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
