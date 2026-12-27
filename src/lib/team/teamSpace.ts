// Whether the team space shows at all, from one switch the backend reports:
// its phone hub lists `team_link.v1` while team chat is both offered to this
// computer and chosen by its person (`team_switch.rs`; no release offers it
// yet). Nothing shows that cannot work, and turning it on brings the tab and
// the ways in at once. Never a flag of the window's own.
import { hubTeamSpace, onTeamChatTurned, turnTeamChat } from "@/lib/ipc/teamClient";
import { createTeamSpaceSource, type TeamSpaceStatus } from "@/lib/team/teamSpaceSource";

/** The whole window's answer, kept current (`teamSpaceSource.ts`). */
export const teamSpace = createTeamSpaceSource({
	read: hubTeamSpace,
	turn: turnTeamChat,
	onChange: onTeamChatTurned,
});

/** Whether the Channels tab shows: the person's personal workspace is on,
 * or team chat is on, or off with the switch offered, and this device has
 * joined a workspace or its backend hosts one. While team chat is off, the
 * tab says so and turns it on. An empty tab would only take room; the
 * personal workspace's first page is where its first channel is made. */
export function channelsTabShown(
	status: Pick<TeamSpaceStatus, "offered" | "link" | "hosted">,
	joined: number,
	personal = false,
): boolean {
	return personal || ((status.link || status.offered) && (joined > 0 || status.hosted > 0));
}
