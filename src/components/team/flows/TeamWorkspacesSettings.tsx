import { TriangleAlert } from "lucide-react";
import { useEffect, useState } from "react";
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
import { useTeamFlowsView } from "@/lib/team/flows/flowsViewStore";
import {
	WORKSPACE_ACTIONS,
	type WorkspaceQuestion,
	type WorkspaceSettingsRow,
	inviteRoleLabel,
	membersInOrder,
	standingQuestion,
	workspaceControls,
	workspaceSettingsRows,
} from "@/lib/team/flows/workspaceFlows";
import type { TeamOutcome } from "@/lib/team/teamModel";
import { dayLabel } from "@/lib/team/teamTime";
import { cn } from "@/lib/utils";

/** One person in the workspace, with an owner's Remove. */
function MemberRow({
	member,
	removable,
	busy,
	onRemove,
}: {
	member: TeamMember;
	removable: boolean;
	busy: boolean;
	onRemove(): void;
}) {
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
					disabled={busy}
					onClick={onRemove}
				>
					{t("team.flows.settings.remove")}
				</Button>
			)}
		</li>
	);
}

/** One workspace: what it is to this person and this computer, who is in,
 * and what may be done with it from here. It asks one thing at a time and
 * sends one request at a time, so no two entries are signed at once. */
function WorkspaceSection({
	row,
	first,
	onInviteOwner,
}: {
	row: WorkspaceSettingsRow;
	first: boolean;
	onInviteOwner(): void;
}) {
	const { actions } = useTeamFlows();
	const { busy, notice, run } = useFlowRequest();
	const [question, setQuestion] = useState<WorkspaceQuestion>();
	const controls = workspaceControls(row);
	// The question being answered stays while its request runs; one that no
	// longer stands is forgotten, so it never comes back by itself.
	const asked = busy ? question : standingQuestion(row, question);
	useEffect(() => {
		if (question && !asked) setQuestion(undefined);
	}, [question, asked]);
	const listed = (member: TeamMember) =>
		row.joined?.members.some((each) => each.principal === member.principal) ??
		false;
	const offered = WORKSPACE_ACTIONS.filter(
		(action) => controls[action.control],
	);
	const facts = [
		row.joined
			? t(inviteRoleLabel(row.joined.role))
			: t("team.flows.settings.notIn"),
		row.hosted && t("team.flows.settings.hostedHere"),
		row.hosted?.state === "frozen" && t("team.flows.settings.frozen"),
		row.hosted?.state === "unavailable" && t("team.flows.settings.unavailable"),
		// Why Forget is offered.
		row.joined?.stranded &&
			(row.joined.stranded.because === "silent"
				? t("team.flows.settings.silentSince", { day: dayLabel(row.joined.stranded.sinceMs, Date.now()) })
				: t("team.flows.settings.hostedElsewhere")),
	].filter(Boolean);
	const answer = (request: () => Promise<TeamOutcome>) =>
		void run(request, () => setQuestion(undefined));
	const confirm = (asking: WorkspaceQuestion) =>
		"remove" in asking ? (
			<InlineConfirmRow
				question={t("team.flows.settings.removeQuestion", {
					name: asking.remove.displayName,
				})}
				confirmLabel={t("team.flows.settings.remove")}
				busy={busy}
				onCancel={() => setQuestion(undefined)}
				onConfirm={() =>
					answer(() => actions.removeMember(row.id, asking.remove.principal))
				}
			/>
		) : (
			<InlineConfirmRow
				question={t(asking.action.question, { name: row.name })}
				confirmLabel={t(asking.action.label)}
				busy={busy}
				onCancel={() => setQuestion(undefined)}
				onConfirm={() => answer(() => actions[asking.action.method](row.id))}
			/>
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
			{/* A host that went back to an older copy can have lost this
			    person's admission, and then says nothing to them (#1402). */}
			{row.joined?.stranded?.because === "silent" && (
				<p className="m-0 text-xs text-muted-foreground">
					{t("team.flows.settings.maybeRestored")}
				</p>
			)}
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
					{membersInOrder(row.joined.members).map((member) =>
						asked &&
						"remove" in asked &&
						asked.remove.principal === member.principal ? (
							<li key={member.principal}>{confirm(asked)}</li>
						) : (
							<MemberRow
								key={member.principal}
								member={member}
								removable={controls.removeMembers}
								busy={busy || asked !== undefined}
								onRemove={() => setQuestion({ remove: member })}
							/>
						),
					)}
				</ul>
			)}
			{/* A removal whose member has left the list (while its prompt was
			    up) is still being answered: it shows here until it ends. */}
			{asked && ("action" in asked || !listed(asked.remove))
				? confirm(asked)
				: offered.length > 0 && (
						<div className="flex flex-wrap gap-2">
							{offered.map((action) => (
								<Button
									key={action.control}
									type="button"
									size="sm"
									variant="outline"
									disabled={busy || asked !== undefined}
									onClick={() =>
										"question" in action
											? setQuestion({ action })
											: answer(() => actions[action.method](row.id))
									}
								>
									{t(action.label)}
								</Button>
							))}
						</div>
					)}
			{controls.soleOwner && (
				<div className="flex flex-wrap items-center gap-x-3 gap-y-2">
					<p className="m-0 text-xs text-muted-foreground">
						{t("team.flows.settings.soleOwner")}
					</p>
					{controls.inviteOwner && (
						<Button
							type="button"
							size="xs"
							variant="outline"
							disabled={busy || asked !== undefined}
							onClick={onInviteOwner}
						>
							{t("team.flows.created.inviteOwner")}
						</Button>
					)}
				</div>
			)}
			{notice && <TeamInlineNotice notice={notice} />}
		</section>
	);
}

/** Settings → Workspaces: every workspace this app is in and every one this
 * computer hosts, with their members, leaving, removing, and the host's
 * freeze, unfreeze and delete. */
export function TeamWorkspacesSettings({ onClose }: { onClose(): void }) {
	const { snapshot, actions } = useTeamFlows();
	const openFlow = useTeamFlowsView((view) => view.open);
	// What the hub says changes on its own (a host silent for a week): read
	// again each time the page opens.
	useEffect(() => {
		void actions.readHosting();
	}, [actions]);
	const rows = workspaceSettingsRows(snapshot.workspaces, snapshot.hosted);
	// Not listed yet: nothing says there is none.
	if (rows.length === 0 && snapshot.ready === false) {
		return (
			<PageTitle
				title={t("team.flows.settings.title")}
				desc={t("team.flows.settings.description")}
			/>
		);
	}
	return (
		<>
			<PageTitle
				title={t("team.flows.settings.title")}
				desc={t("team.flows.settings.description")}
			/>
			{rows.length === 0 ? (
				// The only way in before there is a workspace: the Channels tab
				// shows once there is one. Settings closes first; each flow is a
				// dialog of its own.
				<div className="flex flex-col items-start gap-3 pt-2">
					<p className="m-0 text-sm text-muted-foreground">
						{t("team.flows.settings.empty")}
					</p>
					<div className="flex gap-2">
						<Button
							type="button"
							size="sm"
							onClick={() => {
								onClose();
								openFlow({ kind: "create" });
							}}
						>
							{t("team.flows.start.create")}
						</Button>
						<Button
							type="button"
							size="sm"
							variant="outline"
							onClick={() => {
								onClose();
								openFlow({ kind: "join" });
							}}
						>
							{t("team.flows.start.join")}
						</Button>
					</div>
				</div>
			) : (
				<div className="flex w-full flex-col">
					{rows.map((row, index) => (
						<WorkspaceSection
							key={row.id}
							row={row}
							first={index === 0}
							// Settings closes first: the invite is a dialog of its own.
							onInviteOwner={() => {
								onClose();
								openFlow({
									kind: "invite",
									organization: row.id,
									role: "owner",
								});
							}}
						/>
					))}
				</div>
			)}
		</>
	);
}
