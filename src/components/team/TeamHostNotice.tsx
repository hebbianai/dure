import type { ReactNode } from "react";
import { Alert } from "@/components/ui/alert";
import { t } from "@/lib/i18n";
import type { TeamChannelsSnapshot, TeamListedConversation } from "@/lib/team/teamModel";

/** One line that heads the Channels view, on the conversation header's size
 * and insets: the tone on the glyph, and at most one action. */
export function TeamStrip({ slot, action, children }: { slot: string; action?: ReactNode; children: ReactNode }) {
	return (
		<Alert
			tone="warn"
			surface="strip"
			role="status"
			data-slot={slot}
			className="shrink-0 pt-1.5 pr-2 pl-4 text-xs"
			action={action}
		>
			{children}
		</Alert>
	);
}

/** What the person is told where the workspace's host shows something else
 * than this app followed: of its members or of conversations left out, above
 * whatever shows, and of the conversation that shows. The app goes on
 * showing what it held; what to do about it is the people's to settle. */
export function TeamHostNotice({
	organization,
	selected,
}: {
	organization: TeamChannelsSnapshot["organizations"][number];
	selected?: TeamListedConversation;
}) {
	return (
		<>
			{organization.membershipConflict && <TeamStrip slot="team-host-members">{t("team.host.members")}</TeamStrip>}
			{organization.leftOut && <TeamStrip slot="team-host-left-out">{t("team.host.leftOut")}</TeamStrip>}
			{selected?.listedOtherwise && <TeamStrip slot="team-host-place">{t("team.host.place")}</TeamStrip>}
		</>
	);
}
