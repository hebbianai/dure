// The person's personal workspace (#2651), asked through one native command,
// `hub_personal` (`src-tauri/src/hub/personal.rs`). It passes each `team.*`
// operation on to this computer's backend as it is. For a server's it says
// what may go there and checks what comes back.
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { PRESENTED_MEDIA_SCHEME } from "@/lib/files/presentedMedia";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { readTeamError } from "@/lib/team/client/contract";
import type { PersonalCalls, PersonalWorkspaceFacts } from "@/lib/team/client/personalTeamClient";
import type { SecretCalls } from "@/lib/team/client/secretActions";
import { record } from "@/lib/team/client/wireReaders";
import type { FileCalls } from "@/lib/team/client/workspaceFiles";
import { settleWithin } from "@/lib/scheduling/settleWithin";
import type { TeamOutcome } from "@/lib/team/teamModel";

type Operation = "status" | "switch" | "query" | "command" | "watch" | "agents" | "open" | "upload" | "file" | "secret";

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

/** What the backend says of the person's personal workspace. */
export interface PersonalSpaceStatus {
	/** This computer's backend has one: Settings shows its switch. */
	offered: boolean;
	/** Its switch: the person turned it on. Off until they do. */
	on: boolean;
	/** While it is on and open: which it is, and who its person is. */
	workspace?: PersonalWorkspaceFacts;
	/** On, and it could not be opened. */
	unavailable?: boolean;
}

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

export const personalCalls = {
	...workspaceCalls(HERE),
	agents: ({ agents, principals }) => askWorkspace(HERE, "agents", { agents, principals }),
} satisfies PersonalCalls & FileCalls;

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

/** The status in a `team.status` answer, when it reads as one. */
export function readPersonalStatus(value: unknown): PersonalSpaceStatus | undefined {
	const personal = record(record(value)?.personal);
	if (!personal || typeof personal.on !== "boolean") return undefined;
	if (!personal.on) return { offered: true, on: false };
	const { organizationId, person } = personal;
	if (typeof organizationId === "string" && typeof person === "string")
		return { offered: true, on: true, workspace: { organization: organizationId, person } };
	return { offered: true, on: true, unavailable: true };
}

/** What a backend from before the personal workspace says, by its want of
 * the operation: there is none to turn on. */
const NONE: PersonalSpaceStatus = { offered: false, on: false };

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

/** Turns the workspace on or off. Taken, the backend keeps it, and every
 * window hears of it. */
export async function turnPersonal(on: boolean): Promise<TeamOutcome> {
	try {
		await askWorkspace(HERE, "switch", { on });
		return { taken: true };
	} catch (error) {
		return { taken: false, notice: readTeamError(error).refused };
	}
}

/** Each time a window turned the workspace on or off. */
export const onPersonalTurned = (changed: (news: { off: boolean }) => void): Promise<() => void> =>
	listen<unknown>("hub://personal-switch", ({ payload }) => changed({ off: record(payload)?.on === false }));
