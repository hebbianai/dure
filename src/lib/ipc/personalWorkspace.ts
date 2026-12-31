// The person's personal workspace (#2651), asked through one native command,
// `hub_personal` (`src-tauri/src/hub/personal.rs`). It passes each `team.*`
// operation on to this computer's backend as it is. For a server's it says
// what may go there and checks what comes back.
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { PRESENTED_MEDIA_SCHEME } from "@/lib/files/presentedMedia";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { readTeamError } from "@/lib/team/client/contract";
import type { PersonalCalls, PersonalWorkspaceFacts } from "@/lib/team/client/personalTeamClient";
import { readHeldSecrets } from "@/lib/team/client/askContract";
import type { ServerOnce } from "@/lib/team/teamModel";
import type { SecretCalls } from "@/lib/team/client/secretActions";
import { record } from "@/lib/team/client/wireReaders";
import type { FileCalls } from "@/lib/team/client/workspaceFiles";
import { settleWithin } from "@/lib/scheduling/settleWithin";

type Operation = "status" | "query" | "command" | "watch" | "open" | "upload" | "file" | "secret";

/** A backend, by its profile, with who the person is on a server's once
 * known. Each request names one, this computer's as well: the command refuses
 * one that doesn't. */
interface WorkspaceBackend {
	profile: string;
	person?: string;
}

const HERE: WorkspaceBackend = { profile: LOCAL_BACKEND_PROFILE };

export async function askWorkspace(backend: WorkspaceBackend, operation: Operation, body: Record<string, unknown>) {
	try {
		return await invoke<unknown>("hub_personal", { backend, operation, body });
	} catch (error) {
		// The active workspace can change before this request finishes.
		if (record(error)?.code === "team_unreachable") throw { code: "team_unreachable", profile: backend.profile };
		throw error;
	}
}

/** What this computer's backend says of the personal workspace:
 * - `open`: founded and open (`organizationId` and `person`), whatever `on` says;
 * - `empty`: keeps agent messages (`kept_notices.v1`), not founded yet;
 * - `unavailable`: kept here, and could not be opened;
 * - `none`: an older backend with no kept personal workspace to mount. */
export type PersonalSpaceStatus =
	| { status: "open"; workspace: PersonalWorkspaceFacts }
	| { status: "empty" }
	| { status: "unavailable" }
	| { status: "none" };

/** What a backend lists in `team.status` once it founds the personal workspace
 * on first agent message or conversation open, even while the old switch is off. */
const KEPT_NOTICES = "kept_notices.v1";

/** How long the backend's word is waited for: it opens the workspace, and
 * founds it the first time, before it answers. */
const ANSWER_MS = 30_000;

/** The requests every backend takes. */
export const workspaceCalls = (backend: WorkspaceBackend) =>
	({
		query: (query, reads?: readonly string[]) => askWorkspace(backend, "query", { query, ...(reads ? { reads } : {}) }),
		command: (command) => askWorkspace(backend, "command", { command }),
		watch: (cursor, limit, reads?: readonly string[]) =>
			askWorkspace(backend, "watch", { limit, ...(cursor === undefined ? {} : { cursor }), ...(reads ? { reads } : {}) }),
		upload: (step) => askWorkspace(backend, "upload", step),
		file: (asked) => askWorkspace(backend, "file", asked),
		streamVideo: async (conversation, file, seq) => {
			const token = await invoke<string>("open_work_video", { video: { backend, conversation, seq, file } });
			const release = () => {
				void invoke("close_work_video", { token }).catch((error) => console.error("[work video]", error));
			};
			try {
				return { src: convertFileSrc(token, PRESENTED_MEDIA_SCHEME), release };
			} catch (error) {
				release();
				throw error;
			}
		},
	}) satisfies PersonalCalls & FileCalls;

export const personalCalls = workspaceCalls(HERE);

// Loading a conversation may reveal several recent answers. Only one
// inspection per server may start a login at a time. Never queue a value.
const inspecting = new Map<string, Promise<void>>();

async function inspectInOrder<T>(profile: string, read: () => Promise<T>): Promise<T> {
	const previous = inspecting.get(profile) ?? Promise.resolve();
	const result = previous.then(read);
	const done = result.then(() => {}, () => {});
	inspecting.set(profile, done);
	try {
		return await result;
	} finally {
		if (inspecting.get(profile) === done) inspecting.delete(profile);
	}
}

/** The native command opens a separate verified connection for each call. */
export function serverOnce(profile: string): ServerOnce {
	return async (card, action, binding) => {
		if (!profile || profile === LOCAL_BACKEND_PROFILE) throw new Error("missing server");
		const call = () => askWorkspace({ profile }, "secret", { card, action, binding });
		const reply = record(await ("inspect" in action ? inspectInOrder(profile, call) : call()));
		if (reply?.noRoom === true) throw { because: "no_room" };
		const cards = readHeldSecrets(reply);
		if (!reply || typeof reply.binding !== "string" || !reply.binding || (binding && reply.binding !== binding)
			|| typeof reply.nowMs !== "number" || !Number.isSafeInteger(reply.nowMs)
			|| typeof reply.ready !== "boolean" || !cards || cards.length > 1 || (cards[0] && cards[0].seq !== card.seq))
			throw new Error("invalid preview");
		return { binding: reply.binding, ready: reply.ready, held: cards[0], nowMs: reply.nowMs };
	};
}

/** The person's part in a value an agent's command asks for (#2843):
 * this computer's backend alone takes it, and holds it in memory. */
export const secretCalls = {
	preview: (preview) => askWorkspace(HERE, "secret", { schemaVersion: 1, preview }),
	sendFirst: (target, label, value, deadlineMs) =>
		askWorkspace(HERE, "secret", { schemaVersion: 1, sendFirst: { target, label, value, ...(deadlineMs !== undefined ? { deadlineMs } : {}) } }),
	offer: (conversation, seq, until) =>
		askWorkspace(HERE, "secret", { schemaVersion: 1, offer: { conversation, seq, ...(until ? { until } : {}) } }),
	give: (conversation, seq, value, deadlineMs) =>
		askWorkspace(HERE, "secret", { schemaVersion: 1, give: { conversation, seq, value, ...(deadlineMs !== undefined ? { deadlineMs } : {}) } }),
	takeBack: (conversation: string, seq: number) =>
		askWorkspace(HERE, "secret", { schemaVersion: 1, takeBack: { conversation, seq } }),
	notices: () => askWorkspace(HERE, "secret", { schemaVersion: 1, notices: true }),
	told: (conversation, seq) => askWorkspace(HERE, "secret", { schemaVersion: 1, told: { conversation, seq } }),
	held: (conversation, seq, until) =>
		askWorkspace(HERE, "secret", { schemaVersion: 1, held: seq === undefined ? { conversation } : { conversation, seq, ...(until ? { until } : {}) } }),
} satisfies SecretCalls;

/** The status in a `team.status` answer, when it reads as one. Ignores the
 * retired `on` switch so a founded workspace always opens, whatever `on` says. */
export function readPersonalStatus(value: unknown): PersonalSpaceStatus | undefined {
	const personal = record(record(value)?.personal);
	if (!personal) return undefined;
	const { organizationId, person, unavailable, features } = personal;
	if (typeof organizationId === "string" && typeof person === "string")
		return { status: "open", workspace: { organization: organizationId, person } };
	if (unavailable !== undefined && unavailable !== false && unavailable !== null)
		return { status: "unavailable" };
	if (Array.isArray(features) && features.includes(KEPT_NOTICES))
		return { status: "empty" };
	// An older backend without kept notices whose switch is on still failed to
	// open when it omits workspace identifiers; one whose switch is off has no
	// workspace to mount (no error, no retry loop).
	if (personal.on === true) return { status: "unavailable" };
	if (personal.on === false) return { status: "none" };
	return undefined;
}

/** What a backend from before the personal workspace says, by its want of
 * the operation: there is none to mount. */
const NONE: PersonalSpaceStatus = { status: "none" };

/** The backend's word on the workspace; `undefined` when it could not say,
 * or did not within `ANSWER_MS`, such as a backend still coming up. */
export async function personalSpace(): Promise<PersonalSpaceStatus | undefined> {
	try {
		const read = await settleWithin(askWorkspace(HERE, "status", {}), ANSWER_MS, undefined);
		return readPersonalStatus(read);
	} catch (error) {
		return readTeamError(error).refused.reason === "hosting.update" ? NONE : undefined;
	}
}
