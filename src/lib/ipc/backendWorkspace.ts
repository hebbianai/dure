// The person's personal workspace on one of their backends (#2825). This
// computer's own is asked over the app's local link; a server's through one
// native command, `hub_server_personal`
// (`src-tauri/src/hub/server_workspace.rs`), over the connection this app has
// to it. That command says which requests may go to a server and checks what
// one answers.
import { invoke } from "@tauri-apps/api/core";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { personalCalls, readPersonalAnswer } from "@/lib/ipc/personalWorkspace";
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

/** How a server is named in a request: by its backend profile, with who the
 * person is there once known. */
interface Server {
	profile: string;
	person?: string;
}

const call = (server: Server, operation: string, body: Record<string, unknown>) =>
	invoke<unknown>("hub_server_personal", { server, operation, body });

/** A backend's word on its workspace: open, from before it kept what its
 * agents say, or no word for now. */
export type WorkspaceStatus =
	| { says: "open"; workspace: PersonalWorkspaceFacts }
	| { says: "old" }
	| { says: "unreachable" };

const record = (value: unknown): Record<string, unknown> | undefined =>
	typeof value === "object" && value !== null && !Array.isArray(value)
		? (value as Record<string, unknown>)
		: undefined;

export async function backendWorkspace(profile: string): Promise<WorkspaceStatus> {
	let answered: unknown;
	try {
		answered = await (profile === LOCAL_BACKEND_PROFILE ? readPersonalAnswer() : call({ profile }, "status", {}));
	} catch (error) {
		return { says: FROM_BEFORE.has(readTeamError(error).refused.reason) ? "old" : "unreachable" };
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

/** The requests of `PersonalCalls` to the backend behind `profile`, where the
 * person is `person`. A server is not asked which agents it runs: each row of
 * the list says who it is with. */
export function backendCalls(profile: string, person: string): PersonalCalls {
	if (profile === LOCAL_BACKEND_PROFILE) return personalCalls;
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
