// What the store's reads of a host share.
import type { TeamAnswer, TeamQuery, TeamRefused } from "@/lib/team/client/contract";
import type { withAnswer } from "@/lib/team/client/workspaceState";
import type { OrganizationId } from "@/lib/team/teamModel";

export const UNREACHABLE: TeamRefused = { refused: { reason: "unavailable" } };

/** Not reached, or too busy to read: to be read again later. */
export const unread = (answer: unknown): answer is TeamRefused =>
	typeof answer === "object" &&
	answer !== null &&
	"refused" in answer &&
	[UNREACHABLE.refused.reason, "busy"].includes((answer as TeamRefused).refused.reason);

/** Refused by a host that does not serve what was asked, as one older than
 * the read refuses it: asking that host again will not change it. */
export const notServed = (answer: unknown): answer is TeamRefused =>
	typeof answer === "object" &&
	answer !== null &&
	"refused" in answer &&
	["feature_missing", "unsupported"].includes((answer as TeamRefused).refused.reason);

/** Asks a host. `take` takes an answer in, this one or one made of several,
 * as of when this was asked: what came since is applied over it. */
export type AskHost = (
	organization: OrganizationId,
	query: TeamQuery,
	asked: Parameters<typeof withAnswer>[2],
) => Promise<{ answer: TeamAnswer | TeamRefused; take: (answer: TeamAnswer | TeamRefused) => void }>;
