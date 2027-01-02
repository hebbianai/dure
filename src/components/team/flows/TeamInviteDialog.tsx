import { Check, Copy, Hash, Lock } from "lucide-react";
import { useId, useState } from "react";
import { DialogActionFooter } from "@/components/common/DialogActionFooter";
import { DialogNotice } from "@/components/common/DialogNotice";
import { useCopyFeedback } from "@/components/common/useCopyFeedback";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamChoiceRow } from "@/components/team/TeamChoiceRow";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import { TeamAgentInvite } from "@/components/team/flows/TeamAgentInvite";
import { TeamFlowDialog } from "@/components/team/flows/TeamFlowDialog";
import {
	useFlowRequest,
	useFollowWaiting,
	useTeamFlows,
} from "@/components/team/flows/TeamFlowsContext";
import { Button, ConfirmationButton } from "@/components/ui/button";
import {
	DialogDescription,
	DialogFooter,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { Label } from "@/components/ui/label";
import { Segmented } from "@/components/ui/segmented";
import { Input } from "@/components/ui/input";
import { t } from "@/lib/i18n";
import type { AgentChannel, PendingAgentChannel } from "@/lib/team/agentChannels";
import type {
	TeamInviteRole,
	TeamOpenInvite,
} from "@/lib/team/flows/flowsModel";
import { useTeamFlowsView } from "@/lib/team/flows/flowsViewStore";
import {
	INVITE_ROLES,
	MAX_INVITE_CONVERSATIONS,
	inviteChannels,
	inviteRoleLabel,
	invitesInOrder,
} from "@/lib/team/flows/workspaceFlows";
import type {
	ConversationId,
	OrganizationId,
	TeamListedConversation,
} from "@/lib/team/teamModel";
import { momentLabel } from "@/lib/ui/moment";

/** One channel the invite can bring someone into, chosen or not. */
function ChannelChoice({
	listed,
	chosen,
	disabled,
	onToggle,
}: {
	listed: TeamListedConversation;
	chosen: boolean;
	disabled: boolean;
	onToggle(): void;
}) {
	const Glyph = listed.conversation.visibility === "private" ? Lock : Hash;
	return (
		<TeamChoiceRow
			chosen={chosen}
			disabled={disabled}
			icon={<Glyph aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />}
			label={listed.conversation.name}
			onToggle={onToggle}
		/>
	);
}

/** An invite nobody has used yet, with the inviter's own cancel. */
function OpenInviteRow({
	organization,
	invite,
}: {
	organization: OrganizationId;
	invite: TeamOpenInvite;
}) {
	const { actions } = useTeamFlows();
	const { busy, notice, run } = useFlowRequest();
	const channels = invite.conversations.length;
	return (
		<li className="flex flex-col gap-1 py-1">
			<div className="flex items-center gap-2 text-xs">
				<span className="min-w-0 flex-1 truncate text-sidebar-foreground">
					{t(inviteRoleLabel(invite.role))}
					<span className="text-muted-foreground">
						{" · "}
						{t("team.flows.invite.until", {
							time: momentLabel(invite.expiresAtMs, Date.now()),
						})}
						{channels > 0 &&
							` · ${channels === 1 ? t("team.flows.invite.channelCount.one") : t("team.flows.invite.channelCount", { count: channels })}`}
					</span>
				</span>
				<button
					type="button"
					disabled={busy}
					className="shrink-0 text-xs text-muted-foreground underline-offset-4 hover:text-foreground hover:underline disabled:opacity-50"
					onClick={() =>
						void run(() => actions.cancelInvite(organization, invite.key))
					}
				>
					{busy ? t("team.flows.confirming") : t("team.flows.invite.cancel")}
				</button>
			</div>
			{notice && <TeamInlineNotice notice={notice} />}
		</li>
	);
}

function InviteForm({
	organization,
	initialRole,
	onMade,
}: {
	organization: OrganizationId;
	initialRole: TeamInviteRole;
	onMade(link: string, expiresAtMs: number): void;
}) {
	const channelsSource = useTeamChannels();
	const { snapshot, actions } = useTeamFlows();
	const close = useTeamFlowsView((view) => view.close);
	const [role, setRole] = useState<TeamInviteRole>(initialRole);
	const [chosen, setChosen] = useState<readonly ConversationId[]>([]);
	// The link is shown once, here: the dialog holds until it comes.
	const { busy, notice, run } = useFlowRequest({ holds: true });
	const channelsLabel = useId();
	const name =
		channelsSource.snapshot.organizations.find(
			(each) => each.id === organization,
		)?.name ?? "";
	const channels = inviteChannels(
		channelsSource.snapshot.conversations.get(organization) ?? [],
	);
	const open = invitesInOrder(snapshot.invites.get(organization) ?? []);
	const full = chosen.length >= MAX_INVITE_CONVERSATIONS;
	const roleWords = INVITE_ROLES.find((each) => each.role === role);
	const toggle = (id: ConversationId) =>
		setChosen((list) =>
			list.includes(id) ? list.filter((each) => each !== id) : [...list, id],
		);
	const make = () =>
		void run(
			() => actions.invite(organization, { role, conversations: chosen }),
			({ link, expiresAtMs }) => onMade(link, expiresAtMs),
		);
	return (
		<>
			<DialogHeader>
				<DialogTitle>{t("team.flows.invite.title", { name })}</DialogTitle>
				<DialogDescription>
					{t("team.flows.invite.description")}
				</DialogDescription>
			</DialogHeader>
			<div className="grid gap-2">
				<Segmented
					variant="pills"
					aria-label={t("team.flows.invite.role")}
					value={role}
					onChange={setRole}
					options={INVITE_ROLES.map((each) => ({
						value: each.role,
						label: t(each.label),
					}))}
				/>
				{roleWords && (
					<p className="m-0 text-meta text-muted-foreground">
						{t(roleWords.description)}
					</p>
				)}
			</div>
			{channels.length > 0 && (
				<div className="grid gap-1.5">
					<Label id={channelsLabel}>{t("team.flows.invite.channels")}</Label>
					<div
						role="group"
						aria-labelledby={channelsLabel}
						className="-mx-2 max-h-44 overflow-y-auto"
					>
						{channels.map((listed) => (
							<ChannelChoice
								key={listed.conversation.id}
								listed={listed}
								chosen={chosen.includes(listed.conversation.id)}
								disabled={full || busy}
								onToggle={() => toggle(listed.conversation.id)}
							/>
						))}
					</div>
					{full && (
						<p className="m-0 text-meta text-muted-foreground">
							{t("team.flows.invite.channelsFull", {
								count: MAX_INVITE_CONVERSATIONS,
							})}
						</p>
					)}
				</div>
			)}
			{open.length > 0 && (
				<section
					aria-label={t("team.flows.invite.open")}
					className="grid gap-0.5"
				>
					<h3 className="m-0 text-meta font-medium text-muted-foreground">
						{t("team.flows.invite.openCount", { count: open.length })}
					</h3>
					<ul className="m-0 max-h-40 list-none overflow-y-auto p-0">
						{open.map((invite) => (
							<OpenInviteRow
								key={invite.key}
								organization={organization}
								invite={invite}
							/>
						))}
					</ul>
				</section>
			)}
			{notice && <TeamInlineNotice notice={notice} />}
			<DialogActionFooter
				onCancel={close}
				confirmLabel={t("team.flows.invite.make")}
				busyLabel={t("team.flows.confirming")}
				busy={busy}
				onConfirm={make}
			/>
		</>
	);
}

/** The link, shown once: the app keeps no copy of the invite's key, so
 * closing this is the end of it (3.3). */
function InviteLink({
	link,
	expiresAtMs,
	agent,
}: {
	link: string;
	expiresAtMs: number;
	agent?: AgentChannel | PendingAgentChannel;
}) {
	const { open, close } = useTeamFlowsView();
	useFollowWaiting(agent?.organization);
	const { status, copy } = useCopyFeedback();
	return (
		<>
			<DialogHeader>
				<DialogTitle>{t("team.flows.link.title")}</DialogTitle>
				<DialogDescription>
					{t("team.flows.link.description", {
						time: momentLabel(expiresAtMs, Date.now()),
					})}
					{agent && ` ${t("team.flows.inviteAgent.mac")}`}
				</DialogDescription>
			</DialogHeader>
			{agent && <p className="m-0 text-xs wrap-anywhere">
				{t("team.flows.inviteAgent.member", { agent: agent.agentName })}
			</p>}
			<div className="grid gap-2">
				<Input
					readOnly
					value={link}
					aria-label={t("team.flows.link.label")}
					spellCheck={false}
					className="font-mono text-xs"
					onFocus={(event) => event.currentTarget.select()}
				/>
				<div className="flex items-center gap-2">
					<Button
						type="button"
						size="sm"
						variant="outline"
						onClick={() => void copy(link)}
					>
						{status === "copied" ? (
							<Check data-icon="inline-start" />
						) : (
							<Copy data-icon="inline-start" />
						)}
						{status === "copied"
							? t("team.flows.link.copied")
							: t("common.copyLink")}
					</Button>
					{status === "failed" && (
						<span role="status" className="text-meta text-status-warn">
							{t("team.flows.link.copyFailed")}
						</span>
					)}
				</div>
			</div>
			<DialogNotice>{t("team.flows.link.once")}</DialogNotice>
			<p className="m-0 text-xs text-muted-foreground">
				{t("team.flows.link.next")}
			</p>
			<DialogFooter>
				<ConfirmationButton onClick={() => agent ? open({ kind: "waiting", organization: agent.organization }) : close()}>
					{t("common.done")}
				</ConfirmationButton>
			</DialogFooter>
		</>
	);
}

/** Make a one-use invite link to a workspace, and cancel open ones. */
export function TeamInviteDialog({
	organization,
	role = "member",
	agent,
}: {
	organization: OrganizationId;
	role?: TeamInviteRole;
	agent?: AgentChannel | PendingAgentChannel;
}) {
	const [made, setMade] = useState<{ link: string; expiresAtMs: number }>();
	const onMade = (link: string, expiresAtMs: number) => setMade({ link, expiresAtMs });
	return (
		// Closing a shown link loses it, so only its own Done closes it.
		<TeamFlowDialog closable={!made}>
			{made ? (
				<InviteLink {...made} agent={agent} />
			) : agent ? (
				<TeamAgentInvite setup={agent} onMade={onMade} />
			) : (
				<InviteForm
					organization={organization}
					initialRole={role}
					onMade={onMade}
				/>
			)}
		</TeamFlowDialog>
	);
}
