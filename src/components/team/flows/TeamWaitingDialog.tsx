import { CircleCheck, TriangleAlert } from "lucide-react";
import { useState } from "react";
import { TeamAvatar } from "@/components/team/TeamAvatar";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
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
import { DureLoader } from "@/components/ui/dure-loader";
import { t } from "@/lib/i18n";
import type { TeamWaitingJoin } from "@/lib/team/flows/flowsModel";
import { useTeamFlowsView } from "@/lib/team/flows/flowsViewStore";
import {
	formatJoinCode,
	inviteRoleLabel,
	waitingInOrder,
} from "@/lib/team/flows/workspaceFlows";
import type { ConversationId, OrganizationId } from "@/lib/team/teamModel";

interface Admitted {
	name: string;
	leftOut: readonly ConversationId[];
}

/** One person waiting to be admitted. Admitting raises the OS prompt,
 * which begins with the code: the window never shows it (5.4), except on a
 * test device whose keys are a plain file, where no prompt exists. */
function WaitingRow({
	organization,
	join,
	onAdmitted,
}: {
	organization: OrganizationId;
	join: TeamWaitingJoin;
	onAdmitted(admitted: Admitted): void;
}) {
	const { actions } = useTeamFlows();
	const { busy, notice, run } = useFlowRequest();
	const ready = join.stage === "ready";
	return (
		<li className="flex gap-2.5 py-2">
			<TeamAvatar
				principal={{
					kind: "person",
					id: join.principal,
					name: join.displayName,
					handle: join.handle,
				}}
				size={24}
			/>
			<div className="grid min-w-0 flex-1 gap-1">
				<div className="flex min-w-0 items-center gap-2">
					{/* Whole, however long: the owner admits by them. */}
					<div className="min-w-0 flex-1">
						<p className="m-0 break-words text-sm font-medium text-sidebar-foreground">
							{join.displayName}
						</p>
						<p className="m-0 break-words text-meta text-muted-foreground">
							@{join.handle} · {t(inviteRoleLabel(join.role))}
						</p>
					</div>
					<Button
						type="button"
						size="sm"
						variant="ghost"
						disabled={busy}
						onClick={() =>
							void run(() => actions.refuse(organization, join.principal))
						}
					>
						{t("team.flows.waiting.refuse")}
					</Button>
					<Button
						type="button"
						size="sm"
						disabled={busy || !ready}
						onClick={() =>
							void run(
								() => actions.admit(organization, join.principal),
								({ leftOut }) =>
									onAdmitted({ name: join.displayName, leftOut }),
							)
						}
					>
						{busy && <DureLoader decorative />}
						{t("team.flows.waiting.admit")}
					</Button>
				</div>
				{join.looksLike.map((same) => (
					<p
						key={same.handle}
						className="m-0 flex items-baseline gap-1.5 text-meta text-status-warn"
					>
						<TriangleAlert
							aria-hidden="true"
							className="size-3 shrink-0 translate-y-0.5"
						/>
						{t("team.flows.waiting.looksLike", {
							name: same.name,
							handle: same.handle,
						})}
					</p>
				))}
				{!ready && (
					<p className="m-0 flex items-center gap-1.5 text-meta text-muted-foreground">
						<DureLoader decorative size={10} />
						{t("team.flows.waiting.answering")}
					</p>
				)}
				{ready && join.testCode && (
					<p className="m-0 text-meta text-muted-foreground tabular-nums">
						{t("team.flows.waiting.testCode", {
							code: formatJoinCode(join.testCode),
						})}
					</p>
				)}
				{notice && <TeamInlineNotice notice={notice} />}
			</div>
		</li>
	);
}

/** Who joined with this person's invites and waits for them: admit after
 * hearing the number, or refuse. */
export function TeamWaitingDialog({
	organization,
}: {
	organization: OrganizationId;
}) {
	const channels = useTeamChannels().snapshot;
	const { snapshot } = useTeamFlows();
	useFollowWaiting(organization);
	const close = useTeamFlowsView((view) => view.close);
	const [admitted, setAdmitted] = useState<Admitted>();
	const waiting = waitingInOrder(snapshot.waiting.get(organization) ?? []);
	const name =
		channels.organizations.find((each) => each.id === organization)?.name ?? "";
	const channelName = (id: ConversationId) =>
		[...channels.conversations.values()]
			.flat()
			.find((each) => each.conversation.id === id)?.conversation.name ?? id;
	return (
		<TeamFlowDialog
			// Opening this decides nothing, so no row's button takes focus:
			// the first one would be a refusal.
			onOpenAutoFocus={(event) => {
				event.preventDefault();
				(event.currentTarget as HTMLElement).focus();
			}}
		>
			<DialogHeader>
				<DialogTitle>{t("team.flows.waiting.title", { name })}</DialogTitle>
				<DialogDescription>
					{t("team.flows.waiting.description")}
				</DialogDescription>
			</DialogHeader>
			{admitted && (
				<div
					role="status"
					className="grid gap-0.5 text-xs text-sidebar-foreground"
				>
					<p className="m-0 flex items-center gap-1.5">
						<CircleCheck aria-hidden="true" className="size-3.5" />
						{t("team.flows.waiting.admitted", { name: admitted.name })}
					</p>
					{admitted.leftOut.length > 0 && (
						<p className="m-0 pl-5 text-meta text-muted-foreground">
							{t("team.flows.waiting.leftOut", {
								channels: admitted.leftOut
									.map((id) => `#${channelName(id)}`)
									.join(t("team.list.separator")),
							})}
						</p>
					)}
				</div>
			)}
			{waiting.length === 0 ? (
				<p className="m-0 text-xs text-muted-foreground">
					{t("team.flows.waiting.none")}
				</p>
			) : (
				<ul
					aria-label={t("team.flows.waiting.list")}
					className="m-0 -my-2 max-h-[min(24rem,50vh)] list-none overflow-y-auto p-0"
				>
					{waiting.map((join) => (
						<WaitingRow
							key={join.principal}
							organization={organization}
							join={join}
							onAdmitted={setAdmitted}
						/>
					))}
				</ul>
			)}
			<DialogFooter>
				<ConfirmationButton variant="glass" onClick={close}>
					{t("common.close")}
				</ConfirmationButton>
			</DialogFooter>
		</TeamFlowDialog>
	);
}
