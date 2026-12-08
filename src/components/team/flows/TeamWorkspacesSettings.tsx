import { TriangleAlert } from "lucide-react";
import { useState } from "react";
import { PageTitle } from "@/components/settings/PageTitle";
import { TeamAvatar } from "@/components/team/TeamAvatar";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import {
	useFlowRequest,
	useTeamFlows,
} from "@/components/team/flows/TeamFlowsContext";
import { Button } from "@/components/ui/button";
import { InlineConfirmRow } from "@/components/ui/inline-confirm";
import { t } from "@/lib/i18n";
import type { TeamMember } from "@/lib/team/flows/flowsModel";
import {
	WORKSPACE_ACTIONS,
	type WorkspaceSettingsRow,
	inviteRoleLabel,
	membersInOrder,
	workspaceControls,
	workspaceSettingsRows,
} from "@/lib/team/flows/workspaceFlows";
import { cn } from "@/lib/utils";

/** One person in the workspace, with an owner's Remove. Removing asks in
 * place first, then the OS prompt names who is removed. */
function MemberRow({
	organization,
	member,
	removable,
}: {
	organization: string;
	member: TeamMember;
	removable: boolean;
}) {
	const { actions } = useTeamFlows();
	const { busy, notice, run } = useFlowRequest();
	const [confirming, setConfirming] = useState(false);
	if (confirming) {
		return (
			<li>
				<InlineConfirmRow
					question={t("team.flows.settings.removeQuestion", {
						name: member.displayName,
					})}
					confirmLabel={t("team.flows.settings.remove")}
					busy={busy}
					onCancel={() => setConfirming(false)}
					onConfirm={() =>
						void run(
							() => actions.removeMember(organization, member.principal),
							() => setConfirming(false),
						)
					}
				/>
				{notice && <TeamInlineNotice notice={notice} />}
			</li>
		);
	}
	return (
		<li className="flex min-h-8 items-center gap-2.5">
			<TeamAvatar
				principal={{
					kind: "person",
					id: member.principal,
					name: member.displayName,
					handle: member.handle,
				}}
				size={16}
			/>
			<span className="min-w-0 flex-1 truncate text-sm text-foreground">
				{member.displayName}
				{member.you && (
					<span className="text-muted-foreground">
						{" "}
						({t("team.flows.settings.you")})
					</span>
				)}
				<span className="ml-1.5 text-xs text-muted-foreground">
					@{member.handle}
				</span>
			</span>
			<span className="shrink-0 text-xs text-muted-foreground">
				{t(inviteRoleLabel(member.role))}
			</span>
			{removable && !member.you && (
				<Button
					type="button"
					size="xs"
					variant="ghost"
					onClick={() => setConfirming(true)}
				>
					{t("team.flows.settings.remove")}
				</Button>
			)}
		</li>
	);
}

/** One workspace: what it is to this person and this computer, who is in,
 * and what may be done with it from here. */
function WorkspaceSection({
	row,
	first,
}: {
	row: WorkspaceSettingsRow;
	first: boolean;
}) {
	const { actions } = useTeamFlows();
	const { busy, notice, run } = useFlowRequest();
	type Asked = Extract<
		(typeof WORKSPACE_ACTIONS)[number],
		{ question: string }
	>;
	const [confirming, setConfirming] = useState<Asked>();
	const controls = workspaceControls(row);
	const offered = WORKSPACE_ACTIONS.filter(
		(action) => controls[action.control],
	);
	const facts = [
		row.joined
			? t(inviteRoleLabel(row.joined.role))
			: t("team.flows.settings.notIn"),
		row.hosted && t("team.flows.settings.hostedHere"),
		row.hosted?.state === "frozen" && t("team.flows.settings.frozen"),
	].filter(Boolean);
	const act = (action: (typeof WORKSPACE_ACTIONS)[number]) =>
		void run(
			() => actions[action.method](row.id),
			() => setConfirming(undefined),
		);
	return (
		<section
			aria-label={row.name}
			className={cn(
				"flex w-full flex-col gap-4",
				first ? "pt-2 pb-6" : "border-t border-border py-6",
			)}
		>
			<div className="flex flex-col gap-1.5">
				<h3 className="m-0 truncate text-sm leading-none font-medium text-foreground">
					{row.name}
				</h3>
				<p className="m-0 text-xs text-muted-foreground">{facts.join(" · ")}</p>
			</div>
			{controls.stranger && (
				<p className="m-0 flex items-baseline gap-1.5 text-xs text-status-warn">
					<TriangleAlert
						aria-hidden="true"
						className="size-3 shrink-0 translate-y-0.5"
					/>
					{t("team.flows.settings.stranger", { name: row.name })}
				</p>
			)}
			{row.joined?.role === "owner" && !row.joined.manages && (
				<p className="m-0 text-xs text-muted-foreground">
					{t("team.flows.settings.readOnly")}
				</p>
			)}
			{row.joined && (
				<ul
					aria-label={t("team.flows.settings.members")}
					className="m-0 flex list-none flex-col gap-0.5 p-0"
				>
					{membersInOrder(row.joined.members).map((member) => (
						<MemberRow
							key={member.principal}
							organization={row.id}
							member={member}
							removable={controls.removeMembers}
						/>
					))}
				</ul>
			)}
			{confirming ? (
				<InlineConfirmRow
					question={t(confirming.question, { name: row.name })}
					confirmLabel={t(confirming.label)}
					busy={busy}
					onCancel={() => setConfirming(undefined)}
					onConfirm={() => act(confirming)}
				/>
			) : (
				offered.length > 0 && (
					<div className="flex flex-wrap gap-2">
						{offered.map((action) => (
							<Button
								key={action.control}
								type="button"
								size="sm"
								variant="outline"
								disabled={busy}
								onClick={() =>
									"question" in action ? setConfirming(action) : act(action)
								}
							>
								{t(action.label)}
							</Button>
						))}
					</div>
				)
			)}
			{notice && <TeamInlineNotice notice={notice} />}
		</section>
	);
}

/** Settings → Workspaces: every workspace this app is in and every one this
 * computer hosts, with their members, leaving, removing, and the host's
 * freeze, unfreeze and delete. */
export function TeamWorkspacesSettings() {
	const { snapshot } = useTeamFlows();
	const rows = workspaceSettingsRows(snapshot.workspaces, snapshot.hosted);
	return (
		<>
			<PageTitle
				title={t("team.flows.settings.title")}
				desc={t("team.flows.settings.description")}
			/>
			{rows.length === 0 ? (
				<p className="m-0 pt-2 text-sm text-muted-foreground">
					{t("team.flows.settings.empty")}
				</p>
			) : (
				<div className="flex w-full flex-col">
					{rows.map((row, index) => (
						<WorkspaceSection key={row.id} row={row} first={index === 0} />
					))}
				</div>
			)}
		</>
	);
}
