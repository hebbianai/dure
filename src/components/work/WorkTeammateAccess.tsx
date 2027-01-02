import type { ReactNode } from "react";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import { useFlowRequest, useFollowWaiting, useTeamFlows } from "@/components/team/flows/TeamFlowsContext";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import { type AgentChannel, forgetAgentChannel, type PendingAgentChannel } from "@/lib/team/agentChannels";
import type { TeamOpenInvite } from "@/lib/team/flows/flowsModel";
import { useTeamFlowsView } from "@/lib/team/flows/flowsViewStore";
import type { TeamOutcome } from "@/lib/team/teamModel";
import { teammateName } from "@/lib/work/teammateText";

export function WorkTeammateAccess({ channel, guest, resume, children }: {
	channel: AgentChannel | PendingAgentChannel;
	guest?: { principal: string; displayName: string };
	resume?: boolean;
	children?: ReactNode;
}) {
	const { snapshot, actions } = useTeamFlows();
	const { busy, notice, run } = useFlowRequest();
	const { organization, agentName } = channel;
	const agent = teammateName(agentName);
	const conversation = "conversation" in channel ? channel.conversation : undefined;
	const workspace = snapshot.workspaces.find((entry) => entry.id === organization);
	const alone = workspace?.manages && workspace.role === "owner" &&
		workspace.members.length === 1 && workspace.members[0].you;
	const invites = snapshot.invites.get(organization) ?? [];
	const links = invites.filter((link) => link.role === "member" &&
		link.conversations.length === 1 && link.conversations[0] === conversation);
	const invite = !guest && alone && links.length === 1 ? links[0] : undefined;
	useFollowWaiting(invite ? organization : undefined);

	// An answered invite stays listed until decided. Waiting joins carry
	// its role and expiry but no key. Leave ambiguous matches to Channels.
	const matches = (item: Pick<TeamOpenInvite, "role" | "expiresAtMs">) =>
		invite && item.role === invite.role && item.expiresAtMs === invite.expiresAtMs;
	const pending = snapshot.waiting.get(organization) ?? [];
	const joins = pending.filter(matches);
	if (joins.length > 1 || (joins.length && invites.filter(matches).length !== 1)) return null;
	const waiting = joins[0];
	const person = guest ?? waiting;
	const name = person && teammateName(person.displayName);
	if (resume && !person && alone && !invites.length && !pending.length) return (
		<div className="flex shrink-0 items-center gap-2 border-b px-4 py-2 text-xs text-muted-foreground">
			<span className="min-w-0 flex-1 wrap-anywhere">{workspace.name}</span>
			<Button type="button" size="xs" variant="outline"
				onClick={() => useTeamFlowsView.getState().open({ kind: "resumeAgent", setup: channel })}>
				{t("team.flows.invite.make")}
			</Button>
		</div>
	);
	let end: () => Promise<TeamOutcome>;
	if (guest) end = () => actions.removeMember(organization, guest.principal);
	else if (waiting) end = () => actions.refuse(organization, waiting.principal);
	else if (invite) end = () => actions.cancelInvite(organization, invite.key);
	else return null;
	return (
		<div className="grid min-w-0 gap-2 border-b px-4 py-2 text-xs leading-[18px] wrap-anywhere">
			<div className="flex min-w-0 items-center gap-2 text-muted-foreground">
				<span className="min-w-0 flex-1">
					{waiting ? t("team.flows.waiting.title", { name: agent })
						: guest && name && children ? t("team.flows.inviteAgent.active", { name, agent }) : workspace?.name}
				</span>
				{waiting && (
					<Button type="button" variant="outline" size="xs" disabled={busy}
						onClick={() => useTeamFlowsView.getState().open({ kind: "waiting", organization })}>
						{t("team.flows.waiting.admit")}…
					</Button>
				)}
				<Button type="button" variant="ghost" size="xs" wrap disabled={busy} className="ms-auto font-normal"
					onClick={() => void run(end, () => forgetAgentChannel(organization))}>
					{name ? t("team.flows.inviteAgent.stop", { name })
						: t("team.flows.inviteAgent.withdraw")}
				</Button>
			</div>
			{notice && <TeamInlineNotice notice={notice} />}
			{guest && !busy && children}
		</div>
	);
}
