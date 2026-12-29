import { TriangleAlert } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { FlatRow } from "@/components/settings/FlatRow";
import { PageTitle } from "@/components/settings/PageTitle";
import { TeamAvatar } from "@/components/team/TeamAvatar";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import { usePersonalSpace, useTeamSpace } from "@/components/team/TeamSpaceRoot";
import {
	useFlowRequest,
	useOptionalTeamFlows,
	useTeamFlows,
} from "@/components/team/flows/TeamFlowsContext";
import { Badge } from "@/components/ui/badge";
import { Button, ConfirmationButton } from "@/components/ui/button";
import { InlineConfirmRow } from "@/components/ui/inline-confirm";
import { Switch } from "@/components/ui/switch";
import { listOf, t } from "@/lib/i18n";
import type { TeamHostedWorkspace, TeamMember } from "@/lib/team/flows/flowsModel";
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
import { personalSpace } from "@/lib/team/personalSpace";
import { teamSpace } from "@/lib/team/teamSpace";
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
	paused,
	onInviteOwner,
}: {
	row: WorkspaceSettingsRow;
	first: boolean;
	/** Team chat is off here: nobody's role or people are read. */
	paused: boolean;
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
		paused && t("team.space.paused"),
		row.joined
			? // Not before the people were read: this person is among them.
				!paused && row.joined.members.length > 0 && t(inviteRoleLabel(row.joined.role))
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
			{row.joined && !paused && (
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

/** A switch's request: the refusal it got, until the switch was turned
 * since by another window, and what was asked for last. */
function useSwitchRequest(
	on: boolean,
	turnTo: (on: boolean) => Promise<TeamOutcome>,
	onTaken?: () => void,
) {
	const { busy, notice: refusal, run } = useFlowRequest();
	// A refusal tells of the switch as it stood when it came: turned since, by
	// another window, it is settled.
	const [told, setTold] = useState({ refusal, on, settled: false });
	if (told.refusal !== refusal || told.on !== on)
		setTold({ refusal, on, settled: told.refusal === refusal });
	const notice = told.settled ? undefined : refusal;
	const [wanted, setWanted] = useState(on);
	const turn = (next: boolean) => {
		setWanted(next);
		void run(() => turnTo(next), onTaken);
	};
	return { busy, notice, wanted, turn };
}

/** Whether this window follows the personal workspace for unread counts and
 * shared read state. The workspace itself is there either way: what an agent
 * sends the person is kept whether this is on or off, so turning it off asks
 * nothing. */
export function PersonalSpaceSwitch({ on, unavailable }: { on: boolean; unavailable: boolean }) {
	const { busy, notice, wanted, turn } = useSwitchRequest(on, (next) => personalSpace.turn(next));
	const title = t("team.personal.channelsTab");
	return (
		<div className="flex flex-col gap-3 pt-2">
			<FlatRow
				title={title}
				badge={<Badge size="sm" variant="secondary">{t("team.space.beta")}</Badge>}
				desc={t("team.personal.channelsTabDescription")}
			>
				<Switch checked={on} disabled={busy} aria-label={title} onCheckedChange={turn} />
			</FlatRow>
			{notice ? (
				<TeamInlineNotice notice={notice} />
			) : (
				on && unavailable && <TeamInlineNotice notice={{ reason: "hosting.storage" }} />
			)}
			{/* Refused, and the switch shows off already: pressing it would turn
			    it on. */}
			{!on && !wanted && notice && (
				<Button
					type="button"
					size="xs"
					variant="outline"
					className="self-start"
					disabled={busy}
					onClick={() => turn(false)}
				>
					{t("common.retry")}
				</Button>
			)}
		</div>
	);
}

/** Team chat's switch for this computer. Turning it off asks only where
 * this computer hosts a workspace: its members lose their way in. The row
 * stays as it is and asks in its description's place. */
function TeamChatSwitch({
	on,
	any,
	hosted,
	unlisted,
}: {
	on: boolean;
	any: boolean;
	hosted: readonly TeamHostedWorkspace[];
	/** This computer hosts some, and which ones wasn't read. */
	unlisted: boolean;
}) {
	const [pressed, setPressed] = useState(false);
	const { busy, notice, wanted, turn } = useSwitchRequest(on, (next) => teamSpace.turn(next), () =>
		setPressed(false),
	);
	const toggle = useRef<HTMLButtonElement>(null);
	const confirm = useRef<HTMLButtonElement>(null);
	const again = useRef<HTMLButtonElement>(null);
	const reached = hosted.filter((workspace) => workspace.state !== "unavailable");
	const asks = reached.length > 0 || unlisted;
	const asking = pressed && on && asks;
	// Turned off elsewhere, the question is settled, and never comes back by
	// itself.
	useEffect(() => {
		if (!on) setPressed(false);
	}, [on]);
	// Enter confirms, as in every question asked in place; the switch takes
	// the focus back when it returns and can be pressed, unless the person
	// went on elsewhere meanwhile. So it does from "Try again", which goes as
	// it is pressed; where that is offered (still), it takes the focus itself:
	// the switch shows off, and Enter there would turn team chat on.
	const away = useRef(false);
	useEffect(() => {
		if (asking === away.current || (!asking && busy)) return;
		away.current = asking;
		const next = asking ? confirm.current : (again.current ?? toggle.current);
		if (asking || document.activeElement?.contains(next)) next?.focus();
	}, [asking, busy]);
	const title = t("team.space.title");
	const question =
		reached.length > 0
			? t("team.space.offQuestion", { names: listOf(reached.map((workspace) => workspace.name)) })
			: t("team.space.offQuestionUnnamed");
	return (
		<div
			className="flex flex-col gap-3 pt-2"
			{...(asking
				? {
						role: "alertdialog",
						// Its Escape is the question's, not the dialog's around it.
						"data-slot": "inline-confirm",
						"aria-label": question,
						onKeyDown: (event) => {
							if (event.key !== "Escape") return;
							event.stopPropagation();
							setPressed(false);
						},
					}
				: {})}
		>
			<FlatRow
				title={title}
				badge={<Badge size="sm" variant="secondary">{t("team.space.beta")}</Badge>}
				desc={asking ? question : any ? t("team.space.description") : t("team.space.descriptionNone")}
			>
				{asking ? (
					<div className="flex gap-2">
						<ConfirmationButton type="button" size="xs" variant="glass" disabled={busy} onClick={() => setPressed(false)}>
							{t("common.cancel")}
						</ConfirmationButton>
						<ConfirmationButton ref={confirm} type="button" size="xs" disabled={busy} onClick={() => turn(false)}>
							{t("team.space.turnOff")}
						</ConfirmationButton>
					</div>
				) : (
					<Switch
						ref={toggle}
						checked={on}
						disabled={busy}
						aria-label={title}
						onCheckedChange={(next) => (!next && asks ? setPressed(true) : turn(next))}
					/>
				)}
			</FlatRow>
			{notice && <TeamInlineNotice notice={notice} />}
			{/* Refused, and the switch shows off already: pressing it would turn
			    it on. */}
			{!on && !wanted && notice && (
				<Button
					ref={again}
					type="button"
					size="xs"
					variant="outline"
					className="self-start"
					disabled={busy}
					onClick={() => {
						away.current = true;
						turn(false);
					}}
				>
					{t("common.retry")}
				</Button>
			)}
		</div>
	);
}

/** Settings → Workspaces: team chat's switch where it is offered, then every
 * workspace this app is in and every one this computer hosts, with their
 * members, leaving, removing, and the host's freeze, unfreeze and delete.
 * While it is off, what is left to do with them needs no host. */
export function TeamWorkspacesSettings({ onClose }: { onClose(): void }) {
	const flows = useOptionalTeamFlows();
	const space = useTeamSpace();
	const personal = usePersonalSpace();
	return (
		<>
			<PageTitle
				title={t("team.flows.settings.title")}
				desc={t(personal?.offered ? "team.flows.settings.descriptionPersonal" : "team.flows.settings.description")}
			/>
			{/* First: the team workspaces then follow the switch they belong to. */}
			{personal?.offered && <PersonalSpaceSwitch on={personal.on} unavailable={personal.unavailable === true} />}
			{space?.offered && (
				<TeamChatSwitch
					on={space.link}
					any={space.hosted > 0 || !!flows?.snapshot.workspaces.length || !!flows?.snapshot.hosted.length}
					hosted={flows?.snapshot.hosted ?? []}
					unlisted={space.hosted > 0 && flows?.snapshot.hostedRead === false}
				/>
			)}
			{flows && <Workspaces paused={space?.offered === true && !space.link} onClose={onClose} />}
		</>
	);
}

function Workspaces({ paused, onClose }: { paused: boolean; onClose(): void }) {
	const { snapshot, actions } = useTeamFlows();
	const openFlow = useTeamFlowsView((view) => view.open);
	// What the hub says changes on its own (a host silent for a week): read
	// again each time the page opens.
	useEffect(() => {
		void actions.readHosting();
	}, [actions]);
	const rows = workspaceSettingsRows(snapshot.workspaces, snapshot.hosted);
	if (rows.length === 0) {
		// Not listed yet, nothing says there is none; and off, there is no way
		// in to offer.
		if (snapshot.ready === false || paused) return null;
		// The only way in before there is a workspace: the Channels tab shows
		// once there is one. Settings closes first; each flow is a dialog of
		// its own.
		return (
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
		);
	}
	return (
		<div className="flex w-full flex-col">
			{rows.map((row, index) => (
				<WorkspaceSection
					key={row.id}
					row={row}
					first={index === 0}
					paused={paused}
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
	);
}
