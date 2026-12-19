import { useEffect, useMemo, useRef, useState } from "react";
import { activityLabel } from "@/components/agents/StatusBits";
import { PersonalAddAgents } from "@/components/team/PersonalChannelAgents";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamAvatar } from "@/components/team/TeamAvatar";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import { TeamSidePanel } from "@/components/team/TeamSidePanel";
import { useChannelsSelection } from "@/components/team/useChannelsSelection";
import { Button } from "@/components/ui/button";
import { DisclosureChevron } from "@/components/ui/disclosure-chevron";
import { ScrollArea } from "@/components/ui/scroll-area";
import { t } from "@/lib/i18n";
import { type AgentNode, memberTree, membersLeftOut, subtreeStates } from "@/lib/team/memberTree";
import { nameInWords } from "@/lib/team/principalLine";
import { type ConversationKey, principalName, type TeamChannelsActions, type TeamNotice, type TeamPrincipal } from "@/lib/team/teamModel";
import { agentDisplayState, settle } from "@/lib/team/teamNotices";
import { cn } from "@/lib/utils";

/** A list of members, under its heading when there is more than one. */
function Section({ label, children }: { label?: string; children: React.ReactNode }) {
	return (
		<section className={cn("pb-2", !label && "pt-1")}>
			{label && (
				<h3 className="m-0 flex h-7 items-center px-4 text-meta font-medium text-muted-foreground">
					{label}
				</h3>
			)}
			<ul className="m-0 list-none p-0">{children}</ul>
		</section>
	);
}

function MemberRow({
	principal,
	depth = 0,
	secondary,
	fold,
}: {
	principal: TeamPrincipal;
	depth?: number;
	secondary?: string;
	fold?: React.ReactNode;
}) {
	return (
		<div
			className="flex h-7 min-w-0 items-center gap-1.5 pr-3 text-xs"
			style={{ paddingLeft: `${16 + depth * 16}px` }}
		>
			<TeamAvatar principal={principal} size={16} />
			<span className="min-w-0 truncate text-foreground">{principal.name}</span>
			{secondary && (
				<span className="min-w-0 shrink truncate text-meta text-muted-foreground">
					{secondary}
				</span>
			)}
			{fold}
		</div>
	);
}

/** One agent and, under it, the agents it manages. A folded subtree says
 * how many of them are in each state, never which kinds they are. */
function AgentBranch({ node, depth }: { node: AgentNode; depth: number }) {
	const { snapshot } = useTeamChannels();
	const [open, setOpen] = useState(depth === 0);
	const { agent } = node;
	const states = subtreeStates(node);
	const owner =
		depth === 0 && agent.owner !== snapshot.viewer
			? nameInWords(principalName(snapshot.directory, agent.owner))
			: undefined;
	const outside =
		node.outsideManager &&
		t("team.members.outside", {
			manager: nameInWords(principalName(snapshot.directory, node.outsideManager)),
		});
	const fold =
		node.children.length > 0 ? (
			<button
				type="button"
				aria-expanded={open}
				className="ml-auto flex h-6 shrink-0 items-center gap-1 rounded-md px-1 text-meta text-muted-foreground outline-none hover:bg-glass-tint-hover focus-visible:ring-2 focus-visible:ring-ring/50"
				onClick={() => setOpen(!open)}
			>
				<span className="sr-only">
					{t(open ? "team.members.collapse" : "team.members.expand", { name: agent.name })}
				</span>
				{!open && (
					<span>
						{states
							.map(({ state, count }) =>
								t("team.members.stateCount", {
									count,
									state: activityLabel(agentDisplayState(state)),
								}),
							)
							.join(" · ")}
					</span>
				)}
				<DisclosureChevron open={open} />
			</button>
		) : undefined;
	return (
		<li>
			<MemberRow
				principal={agent}
				depth={depth}
				secondary={[owner, outside].filter(Boolean).join(" · ") || undefined}
				fold={fold}
			/>
			{open && node.children.length > 0 && (
				<ul className="m-0 list-none p-0">
					{node.children.map((child) => (
						<AgentBranch key={child.agent.id} node={child} depth={depth + 1} />
					))}
				</ul>
			)}
		</li>
	);
}

/** Under the members listed, while the host has more: lists the next ones.
 * Never disabled while they are on their way, which would take the focus
 * from whoever presses it again for the page after. */
function ShowMore({ onShow }: { onShow(): ReturnType<TeamChannelsActions["showMoreMembers"]> }) {
	const [busy, setBusy] = useState(false);
	const [refused, setRefused] = useState<TeamNotice>();
	return (
		<div className="flex flex-col items-start gap-1 px-2 pb-3">
			<Button
				type="button"
				size="xs"
				variant="ghost"
				className="text-muted-foreground aria-busy:pointer-events-none aria-busy:opacity-50"
				aria-busy={busy}
				aria-disabled={busy}
				onClick={async () => {
					if (busy) return;
					setBusy(true);
					const outcome = await settle(onShow);
					setBusy(false);
					setRefused(outcome.taken ? undefined : outcome.notice);
				}}
			>
				{t("team.members.showMore")}
			</Button>
			{refused && (
				<div className="px-2">
					<TeamInlineNotice notice={refused} />
				</div>
			)}
		</div>
	);
}

/** A conversation's members: people, then agents as the tree their manager
 * links make, with each agent's live state on its mark. */
export function TeamMemberList({
	conversation,
	title,
	onClose,
}: {
	conversation: ConversationKey;
	title: string;
	onClose(): void;
}) {
	const { snapshot, actions } = useTeamChannels();
	const members = snapshot.members.get(conversation);
	const tree = useMemo(() => memberTree(snapshot, members ?? []), [snapshot, members]);
	const { organization } = useChannelsSelection();
	const leftOut = organization && membersLeftOut(snapshot, organization.id, conversation);
	const hostHasMore = leftOut === "page";
	// In the person's own workspace, which of this computer's agents are in.
	const present = useMemo(
		() =>
			new Set(
				(members ?? []).flatMap((id) => {
					const principal = snapshot.directory.get(id);
					return principal?.kind === "agent" && principal.agentId !== undefined ? [principal.agentId] : [];
				}),
			),
		[snapshot.directory, members],
	);
	// Show more goes with the last page: focus stays with the list it was in.
	const list = useRef<HTMLDivElement>(null);
	const asked = useRef(false);
	useEffect(() => {
		if (hostHasMore || !asked.current) return;
		asked.current = false;
		if (document.activeElement === document.body) list.current?.focus({ preventScroll: true });
	}, [hostHasMore]);
	return (
		<TeamSidePanel
			title={t("team.members.title")}
			context={title}
			backLabel={t("team.panel.back", { name: title })}
			onClose={onClose}
		>
			<ScrollArea className="min-h-0 flex-1">
				<div ref={list} tabIndex={-1} className="outline-none">
					{tree.people.length > 0 && (
						// People alone need no heading: it comes with an Agents one.
						<Section label={tree.agents.length > 0 ? t("team.members.people") : undefined}>
							{tree.people.map((person) => (
								<li key={person.id}>
									<MemberRow
										principal={person}
										// In their own workspace their name says it already.
										secondary={
											person.id === snapshot.viewer && !organization?.personal
												? t("team.members.you")
												: undefined
										}
									/>
								</li>
							))}
						</Section>
					)}
					{tree.agents.length > 0 && (
						<Section label={t("team.members.agents")}>
							{tree.agents.map((node) => (
								<AgentBranch key={node.agent.id} node={node} depth={0} />
							))}
						</Section>
					)}
				</div>
				{hostHasMore ? (
					<ShowMore
						onShow={() => {
							asked.current = true;
							return actions.showMoreMembers(conversation);
						}}
					/>
				) : (
					leftOut === "unnamed" && (
						<p className="m-0 px-4 pb-3 text-meta text-muted-foreground">{t("team.members.more")}</p>
					)
				)}
				{organization?.personal && (
					<PersonalAddAgents conversation={conversation} present={present} />
				)}
			</ScrollArea>
		</TeamSidePanel>
	);
}
