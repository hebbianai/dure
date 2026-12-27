// Where the workspace flows start from inside the Channels view: the
// workspace menu, a row beside the conversations for a join under way or
// people waiting to be admitted, and the start screen before any workspace.
// The dialogs themselves open through `useTeamFlowsView`.
import { LogIn, UserPlus } from "lucide-react";
import type { ReactNode } from "react";
import { PaneEmptyState } from "@/components/common/PaneEmptyState";
import { TeamChannelsMain } from "@/components/team/TeamChannelsMain";
import { TeamChannelsPane } from "@/components/team/TeamChannelsPane";
import { TeamNoticeText } from "@/components/team/TeamNotice";
import { useTeamSpace } from "@/components/team/TeamSpaceRoot";
import { useChannelsSelection } from "@/components/team/useChannelsSelection";
import {
	useFlowRequest,
	useFollowWaiting,
	useOptionalTeamFlows,
	useTeamFlows,
} from "@/components/team/flows/TeamFlowsContext";
import { TeamCreateDialog } from "@/components/team/flows/TeamCreateDialog";
import { TeamInviteDialog } from "@/components/team/flows/TeamInviteDialog";
import { TeamJoinDialog } from "@/components/team/flows/TeamJoinDialog";
import { TeamWaitingDialog } from "@/components/team/flows/TeamWaitingDialog";
import { Button } from "@/components/ui/button";
import {
	DropdownMenuItem,
	DropdownMenuSeparator,
} from "@/components/ui/dropdown-menu";
import { t } from "@/lib/i18n";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import { useTeamFlowsView } from "@/lib/team/flows/flowsViewStore";
import {
	joinNeedsPerson,
	joinStatusKey,
} from "@/lib/team/flows/workspaceFlows";
import { organizationControls } from "@/lib/team/grantedControls";
import { teamSpace } from "@/lib/team/teamSpace";
import { workspaceLabel } from "@/lib/team/workspaceLabel";
import { cn } from "@/lib/utils";

/** The workspace menu's flows, after its list of workspaces. */
export function TeamFlowsMenuItems() {
	const { organization } = useChannelsSelection();
	const { snapshot } = useTeamFlows();
	const open = useTeamFlowsView((view) => view.open);
	const may = organizationControls(organization?.granted ?? []);
	// An invite is signed: only where this app's keys can sign it.
	const signs = snapshot.workspaces.some(
		(workspace) => workspace.id === organization?.id && workspace.manages,
	);
	return (
		<>
			<DropdownMenuSeparator />
			{organization && may.invite && signs && (
				<DropdownMenuItem
					onSelect={() =>
						open({ kind: "invite", organization: organization.id })
					}
				>
					{t("team.flows.menu.invite", { name: workspaceLabel(organization) })}
				</DropdownMenuItem>
			)}
			<DropdownMenuItem onSelect={() => open({ kind: "create" })}>
				{t("team.flows.menu.create")}
			</DropdownMenuItem>
			<DropdownMenuItem onSelect={() => open({ kind: "join" })}>
				{t("team.flows.menu.join")}
			</DropdownMenuItem>
			<DropdownMenuItem onSelect={() => openSettingsPage("workspaces")}>
				{t("team.flows.menu.settings", { page: t("team.flows.settings.title") })}
			</DropdownMenuItem>
		</>
	);
}

function FlowRow({
	icon,
	label,
	status,
	attention,
	onOpen,
}: {
	icon: ReactNode;
	label: string;
	status: string;
	/** The person is needed: the one accent a row may wear. */
	attention: boolean;
	onOpen(): void;
}) {
	return (
		<button
			type="button"
			className="flex h-7 w-full min-w-0 items-center gap-2 rounded-md px-2 text-left text-xs text-sidebar-foreground outline-none hover:bg-glass-tint-hover focus-visible:ring-2 focus-visible:ring-ring/50"
			onClick={onOpen}
		>
			<span className="flex shrink-0 text-muted-foreground [&_svg]:size-3.5">
				{icon}
			</span>
			<span className="min-w-0 flex-1 truncate">{label}</span>
			<span
				className={cn(
					"shrink-0 text-meta tabular-nums",
					attention ? "text-status-warn" : "text-muted-foreground",
				)}
			>
				{status}
			</span>
		</button>
	);
}

/** Rows above the conversations: each join this app runs, and the people
 * waiting for this person to admit them in the workspace shown. Nothing
 * when there is neither. */
export function TeamFlowsRows() {
	const { snapshot } = useTeamFlows();
	const { organization } = useChannelsSelection();
	const open = useTeamFlowsView((view) => view.open);
	// Only an owner who manages it has anyone waiting on them there.
	const owns = snapshot.workspaces.some(
		(workspace) =>
			workspace.id === organization?.id && workspace.role === "owner" && workspace.manages,
	);
	useFollowWaiting(owns ? organization?.id : undefined);
	const waiting = organization
		? (snapshot.waiting.get(organization.id) ?? [])
		: [];
	const ready = waiting.filter((each) => each.stage === "ready").length;
	if (snapshot.joins.length === 0 && waiting.length === 0) return null;
	return (
		<div className="px-1.5 pb-2">
			{snapshot.joins.map((join) => (
				<FlowRow
					key={join.id}
					icon={<LogIn aria-hidden="true" />}
					label={join.organizationName}
					status={t(joinStatusKey(join.progress))}
					attention={joinNeedsPerson(join.progress)}
					onOpen={() => open({ kind: "join", join: join.id })}
				/>
			))}
			{organization && waiting.length > 0 && (
				<FlowRow
					icon={<UserPlus aria-hidden="true" />}
					label={t("team.flows.waiting.row")}
					status={String(waiting.length)}
					attention={ready > 0}
					onOpen={() =>
						open({ kind: "waiting", organization: organization.id })
					}
				/>
			)}
		</div>
	);
}

/** The main area: the Channels view's own once a workspace is there, and
 * the two ways to have one before that. Nothing until the device listed its
 * workspaces: they are no news to the person who has some. */
export function TeamWorkspaceMain() {
	const { organization } = useChannelsSelection();
	const open = useTeamFlowsView((view) => view.open);
	const listed = useOptionalTeamFlows()?.snapshot.ready !== false;
	if (organization) return <TeamChannelsMain />;
	if (!listed) return null;
	return (
		<PaneEmptyState
			title={t("team.flows.start.title")}
			description={t("team.flows.start.description")}
			action={
				<div className="grid gap-2">
					<Button
						type="button"
						size="sm"
						className="w-full"
						onClick={() => open({ kind: "create" })}
					>
						{t("team.flows.start.create")}
					</Button>
					<Button
						type="button"
						size="sm"
						variant="outline"
						className="w-full"
						onClick={() => open({ kind: "join" })}
					>
						{t("team.flows.start.join")}
					</Button>
				</div>
			}
		/>
	);
}

/** The one flow dialog open in this window, if any. */
export function TeamFlowsDialogs() {
	const dialog = useTeamFlowsView((view) => view.dialog);
	switch (dialog?.kind) {
		case "create":
			return <TeamCreateDialog />;
		case "join":
			// A new key per join, so a form left half-filled never carries
			// over to the progress of another.
			return <TeamJoinDialog key={dialog.join ?? "new"} join={dialog.join} />;
		case "invite":
			return (
				<TeamInviteDialog
					key={dialog.organization}
					organization={dialog.organization}
					role={dialog.role}
				/>
			);
		case "waiting":
			return <TeamWaitingDialog key={dialog.organization} organization={dialog.organization} />;
		default:
			return null;
	}
}

/** Whether team chat is off on this computer, with workspaces that wait for
 * it: what the Channels tab is there for then. */
function useTeamChatOff(): boolean {
	const off = useTeamSpace()?.link === false;
	// The person's own workspace (#2651) is this computer's, and needs none
	// of team chat.
	const personal = useChannelsSelection().organization?.personal === true;
	return off && !personal;
}

/** What the Channels tab says while team chat is off: that, and the way to
 * turn it on. */
function TeamChatOff() {
	const { busy, notice, run } = useFlowRequest();
	return (
		<PaneEmptyState
			title={t("team.space.off")}
			description={
				<span role="status">{notice ? <TeamNoticeText notice={notice} /> : t("team.space.offHint")}</span>
			}
			action={
				// As wide as its word: the one thing to do here, not a form's end.
				<Button
					type="button"
					size="sm"
					disabled={busy}
					onClick={() => void run(() => teamSpace.turn(true))}
				>
					{t("team.space.turnOn")}
				</Button>
			}
		/>
	);
}

/** The Channels sidebar as the app shows it: with the flows' menu items and
 * rows once their source is mounted (the team link on, the device client
 * read), and the pane alone until then. */
export function TeamChannelsSidebar() {
	const flows = useOptionalTeamFlows();
	if (useTeamChatOff()) return <TeamChannelsPane paused />;
	return flows ? (
		<TeamChannelsPane menu={<TeamFlowsMenuItems />} rows={<TeamFlowsRows />} />
	) : (
		<TeamChannelsPane />
	);
}

/** The Channels main area as the app shows it: the workspace start screen
 * where the flows' source is mounted and no workspace is chosen. */
export function TeamChannelsMainArea() {
	const flows = useOptionalTeamFlows();
	if (useTeamChatOff()) return <TeamChatOff />;
	return flows ? <TeamWorkspaceMain /> : <TeamChannelsMain />;
}

/** The flow dialogs, where the flows' source is mounted: what the Channels
 * menu and Settings → Workspaces open. */
export function TeamFlowsDialogsHost() {
	return useOptionalTeamFlows() ? <TeamFlowsDialogs /> : null;
}
