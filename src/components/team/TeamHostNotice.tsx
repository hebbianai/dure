import { TriangleAlert } from "lucide-react";
import type { ReactNode } from "react";
import { CHAT_COMPOSER_BOX } from "@/components/agents/chat/ChatComposerShell";
import { useFlowRequest, useOptionalTeamFlows } from "@/components/team/flows/TeamFlowsContext";
import { TeamRestoreNotice } from "@/components/team/TeamRestoreNotice";
import { useChannelsSelection } from "@/components/team/useChannelsSelection";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import { useTeamFlowsView } from "@/lib/team/flows/flowsViewStore";
import { workspaceControls, workspaceSettingsRows } from "@/lib/team/flows/workspaceFlows";
import type { TeamChannelsSnapshot } from "@/lib/team/teamModel";
import { cn } from "@/lib/utils";

/** One line that heads the Channels view, on the conversation header's size
 * and insets: the tone on the glyph, and at most one action. `quiet` where
 * only a part of it is a live region, so that a change elsewhere in it is
 * not read out whole. */
export function TeamStrip({
	slot,
	action,
	quiet,
	children,
}: {
	slot: string;
	action?: ReactNode;
	quiet?: true;
	children: ReactNode;
}) {
	return (
		<Alert
			tone="warn"
			surface="strip"
			role={quiet ? "group" : "status"}
			data-slot={slot}
			className="shrink-0 pt-1.5 pr-2 pl-4 text-xs"
			action={action}
		>
			{children}
		</Alert>
	);
}

/** What the person is told where the workspace's host shows something else
 * than this app followed, of its members or of conversations this app can't
 * show: above whatever shows. It stays until the host shows it as it was;
 * what to do about it is the people's to settle. */
export function TeamHostNotice({ organization }: { organization: TeamChannelsSnapshot["organizations"][number] }) {
	const { owner } = organization;
	return (
		<>
			{organization.restored ? (
				<RestoreNotice key={organization.id} organization={organization} />
			) : (
				organization.membershipConflict && (
					<TeamStrip slot="team-host-members">{t(owner ? "team.host.membersOwner" : "team.host.members")}</TeamStrip>
				)
			)}
			{organization.leftOut && (
				<TeamStrip slot="team-host-left-out">{t(owner ? "team.host.leftOutOwner" : "team.host.leftOut")}</TeamStrip>
			)}
		</>
	);
}

/** The restore notice, with the ordinary removal and invite of the
 * workspace flows: offered where this person manages the workspace from
 * here, as on the Settings page. */
function RestoreNotice({ organization }: { organization: TeamChannelsSnapshot["organizations"][number] }) {
	const flows = useOptionalTeamFlows();
	const { busy, notice, run } = useFlowRequest();
	const row =
		flows &&
		workspaceSettingsRows(flows.snapshot.workspaces, flows.snapshot.hosted).find((each) => each.id === organization.id);
	if (!organization.restored) return null;
	return (
		<TeamStrip slot="team-host-restored" quiet>
			<TeamRestoreNotice
			restored={organization.restored}
			outOfDate={organization.peopleOutOfDate === true}
			owner={organization.owner === true}
			manages={row ? workspaceControls(row).removeMembers : false}
			busy={busy}
			notice={notice}
			onRemove={(person, done) => {
				if (flows) void run(() => flows.actions.removeMember(organization.id, person.principal), done);
			}}
			onInvite={() => useTeamFlowsView.getState().open({ kind: "invite", organization: organization.id })}
			/>
		</TeamStrip>
	);
}

/** Above the composer of a conversation the host tells of as another place:
 * a line, where what is written there was never for someone alone, or the
 * person writes there anyway. */
export function TeamPlaceLine() {
	const { organization } = useChannelsSelection();
	return (
		<p
			role="status"
			data-slot="team-host-place"
			className="m-0 mb-1.5 flex items-baseline gap-1.5 px-2 text-meta text-muted-foreground"
		>
			<TriangleAlert aria-hidden="true" className="size-3 shrink-0 translate-y-0.5 text-status-warn" />
			<span>{t(organization?.owner ? "team.host.placeTellsOwner" : "team.host.placeTells")}</span>
		</p>
	);
}

/** In the composer's place, where others may be able to read what is
 * written for someone: nothing is written there until the person says so. */
export function TeamComposerClosed({ onWriteAnyway }: { onWriteAnyway(): void }) {
	const { organization } = useChannelsSelection();
	return (
		<div
			role="status"
			data-slot="team-composer-closed"
			className={cn(
				CHAT_COMPOSER_BOX,
				"flex-row flex-wrap items-center gap-x-3 gap-y-1 py-2 pl-3 text-[0.92em] @2xl/chat:pl-3.5",
			)}
		>
			<p className="m-0 flex min-w-48 flex-1 gap-2.5 leading-relaxed text-foreground">
				<TriangleAlert aria-hidden="true" className="mt-[0.25em] size-[1.15em] shrink-0 text-status-warn" />
				<span>{t(organization?.owner ? "team.host.placeClosedOwner" : "team.host.placeClosed")}</span>
			</p>
			<Button
				type="button"
				size="xs"
				variant="ghost"
				className="ml-auto text-[length:inherit] font-normal text-muted-foreground"
				onClick={onWriteAnyway}
			>
				{t("team.host.writeAnyway")}
			</Button>
		</div>
	);
}
