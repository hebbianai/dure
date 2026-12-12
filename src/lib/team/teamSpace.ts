// Whether the team space shows at all, from one switch the backend reports:
// its phone hub lists `team_link.v1` while the team organizations' link may
// start here (today a debug build run with DURE_QA_TEAM_LINK=1). A release
// shows nothing that cannot work yet, and turning the link on brings the
// tab and the ways in at once. Never a flag of the window's own.
import { hubTeamSpace } from "@/lib/ipc/teamClient";
import { settleWithin } from "@/lib/scheduling/settleWithin";

/** How long the hub's word is waited for: the backend transport's default
 * deadline for one request. A read still out by then (a status call that
 * hangs while the backend comes up) is one the hub could not answer, and
 * is asked again. */
export const TEAM_SPACE_ANSWER_MS = 10_000;

/** What the phone hub says of the team space on this computer. */
export interface TeamSpaceStatus {
	/** The team link may start: the ways in (create, join) show. */
	link: boolean;
	/** How many team organizations this computer's backend hosts. */
	hosted: number;
	/** Why this computer can't found a workspace now, when the hub says so
	 * before it is asked (`route`: phones can't reach it yet). */
	hosting?: string;
}

/** The phone hub's word: off without the team link, and `undefined` when
 * it could not give one (no hub, or no answer within
 * `TEAM_SPACE_ANSWER_MS`), which shows no team space either but is asked
 * again. */
export function readTeamSpace(): Promise<TeamSpaceStatus | undefined> {
	return settleWithin(hubTeamSpace(), TEAM_SPACE_ANSWER_MS, undefined);
}

/** Whether the Channels tab shows: the link may start, and this device has
 * joined a workspace or its backend hosts one. An empty tab would only take
 * room. */
export function channelsTabShown(status: TeamSpaceStatus, joined: number): boolean {
	return status.link && (joined > 0 || status.hosted > 0);
}
