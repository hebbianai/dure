// The person's personal workspace on any of their backends (#2825): whether
// it is there, and the requests that go to it. A server is asked over the
// connection this app has to it.
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { askWorkspace, personalCalls, workspaceCalls } from "@/lib/ipc/personalWorkspace";
import { readTeamError } from "@/lib/team/client/contract";
import type { PersonalCalls, PersonalWorkspaceFacts } from "@/lib/team/client/personalTeamClient";

/** What a backend lists once it keeps what its agents say to the person and
 * lists it: before that, none of it is asked for. */
const KEEPS_WHAT_AGENTS_SAY = ["kept_notices.v1", "conversations.recent.v1"];
/** What a backend from before the request itself comes to: this computer's,
 * and a server's. */
const FROM_BEFORE: ReadonlySet<string> = new Set(["hosting.update", "hosting.server_update"]);
/** The longest page a server may be asked for. */
const MOST_ITEMS = 50;

/** A backend's word on its workspace: open, not made yet because no agent
 * there said anything, from before it kept what its agents say, or no word
 * for now. */
export type WorkspaceStatus =
	| { says: "open"; workspace: PersonalWorkspaceFacts }
	| { says: "empty" }
	| { says: "old" }
	| { says: "unreachable" };

const record = (value: unknown): Record<string, unknown> | undefined =>
	typeof value === "object" && value !== null && !Array.isArray(value)
		? (value as Record<string, unknown>)
		: undefined;

export async function backendWorkspace(profile: string): Promise<WorkspaceStatus> {
	let answered: unknown;
	try {
		answered = await askWorkspace({ profile }, "status", {});
	} catch (error) {
		return { says: FROM_BEFORE.has(readTeamError(error).refused.reason) ? "old" : "unreachable" };
	}
	const personal = record(record(answered)?.personal);
	const offered = Array.isArray(personal?.features) ? personal.features : [];
	if (!KEEPS_WHAT_AGENTS_SAY.every((feature) => offered.includes(feature))) return { says: "old" };
	const { organizationId, person } = personal ?? {};
	if (typeof organizationId === "string" && typeof person === "string")
		return { says: "open", workspace: { organization: organizationId, person } };
	return { says: personal?.unavailable ? "unreachable" : "empty" };
}

/** The requests of `PersonalCalls` to the backend behind `profile`, where the
 * person is `person`. A server is not asked which agents it runs: each row of
 * the list says who it is with. */
export function backendCalls(profile: string, person: string): PersonalCalls {
	if (profile === LOCAL_BACKEND_PROFILE) return personalCalls;
	const calls = workspaceCalls({ profile, person });
	return { ...calls, watch: (cursor, limit) => calls.watch(cursor, Math.min(limit, MOST_ITEMS)) };
}
