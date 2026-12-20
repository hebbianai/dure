// The personal workspace of the person's agents on a server (#2825): asked
// through one native command, `hub_server_personal`
// (`src-tauri/src/hub/server_workspace.rs`), over the connection this app has
// to that server's backend. That command says which requests may go to a
// server and checks what one answers.
import { invoke } from "@tauri-apps/api/core";
import { readTeamError } from "@/lib/team/client/contract";
import type { PersonalCalls, PersonalWorkspaceFacts } from "@/lib/team/client/personalTeamClient";

/** What a backend lists once it keeps what its agents say to the person and
 * lists it: before that, none of it is asked for. */
const KEEPS_WHAT_AGENTS_SAY = ["kept_notices.v1", "conversations.recent.v1"];
/** The longest page a server may be asked for. */
const MOST_ITEMS = 50;

/** How a server is named in a request: by its backend profile, with who the
 * person is there once known. */
interface Server {
	profile: string;
	person?: string;
}

const call = (server: Server, operation: string, body: Record<string, unknown>) =>
	invoke<unknown>("hub_server_personal", { server, operation, body });

/** A server's word on its workspace: open, from before it kept what its
 * agents say, or no word for now. */
export type ServerWorkspaceStatus =
	| { says: "open"; workspace: PersonalWorkspaceFacts }
	| { says: "old" }
	| { says: "unreachable" };

const record = (value: unknown): Record<string, unknown> | undefined =>
	typeof value === "object" && value !== null && !Array.isArray(value)
		? (value as Record<string, unknown>)
		: undefined;

export async function serverWorkspace(profile: string): Promise<ServerWorkspaceStatus> {
	let answered: unknown;
	try {
		answered = await call({ profile }, "status", {});
	} catch (error) {
		return { says: readTeamError(error).refused.reason === "hosting.update" ? "old" : "unreachable" };
	}
	const personal = record(record(answered)?.personal);
	const offered = Array.isArray(personal?.features) ? personal.features : [];
	if (!KEEPS_WHAT_AGENTS_SAY.every((feature) => offered.includes(feature))) return { says: "old" };
	const { organizationId, person } = personal ?? {};
	// Offered and not open: its backend is still coming up.
	return typeof organizationId === "string" && typeof person === "string"
		? { says: "open", workspace: { organization: organizationId, person } }
		: { says: "unreachable" };
}

/** The requests of `PersonalCalls` to the server behind `profile`, where the
 * person is `person`. Which agents it runs is not asked: each row of the list
 * says who it is with. */
export function serverCalls(profile: string, person: string): PersonalCalls {
	const server: Server = { profile, person };
	return {
		query: (query) => call(server, "query", { query }),
		command: (command) => call(server, "command", { command }),
		watch: (cursor, limit) =>
			call(server, "watch", {
				limit: Math.min(limit, MOST_ITEMS),
				...(cursor === undefined ? {} : { cursor }),
			}),
	};
}
