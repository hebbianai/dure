// The starts that wait for the person to trust their folder (#3460), on this
// computer or a server. The backend there holds each back and says for whom the
// folder would be trusted; it can't trust one on anyone's word. Here the app's
// own command writes the person's answer; a server goes by the app's signature
// on it. The backend then reads the provider's record again.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { FOLDER_WAITING } from "@/lib/agents/startStepWords";
import { t } from "@/lib/i18n";
import { type DureAgentChangeEventV1, subscribeDureAgentChanges } from "@/lib/ipc/dureAgentChanges";
import { createDureBackendRequester, DureBackendRequestError } from "@/lib/ipc/dureBackend";
import type { DureBackendFeedSubscriptionV1 } from "@/lib/ipc/dureBackendFeed";
import { asRecord } from "@/lib/payloadGuards";

/** Why a start ended when the person answered Don't trust. */
export const FOLDER_TRUST_DECLINED = "agent_spawn_folder_not_trusted";

/** Whom a folder is trusted for. */
export interface FolderTrustScope {
	/** The whole path. */
	readonly folder: string;
	readonly provider: string;
	/** The account's folder in the Dure home; null is the person's own login. */
	readonly account: string | null;
}

export interface FolderQuestion extends FolderTrustScope {
	/** The backend profile of the server the start is on. None: this computer. */
	readonly server?: string;
	readonly operationId: string;
	/** The Agent the start makes. Absent from a backend that doesn't say. */
	readonly agentId?: string;
	readonly agentName: string;
	/** Who asked for the start: an Agent, or a Session with the Agent recorded
	 * on it. Null where nobody but the person did. */
	readonly askedBy: { agentId?: string; sessionId?: string } | null;
	/** The schedule whose run the start is: Don't trust pauses it. */
	readonly schedule: { readonly id: string; readonly name: string } | null;
	readonly askedAtMs: number;
	/** The Agent runs already, and moves to `provider` once it is trusted. */
	readonly moves?: boolean;
	/** The start's account was removed or signed in anew, so it can't go on. */
	readonly accountGone: boolean;
}

/** One answer that trusted a folder, as the app keeps it. */
export interface FolderTrustGrant extends FolderTrustScope {
	/** `unknown`: somewhere a later version of Dure knows. */
	readonly answeredOn: "window" | "unknown";
	/** The person's own paired phone, where it was answered there instead. */
	readonly phone?: { readonly name: string; readonly deviceId: string };
	readonly atMs: number;
}

/** A new one for each request: each names its own server, and none is ordered
 * against another. */
const requester = (server?: string) =>
	createDureBackendRequester({
		profileId: server ?? "local",
		invalidResponseCode: "agent_folder_questions_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "agent_folder_questions_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "agent_folder_questions_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});

function invalidResponse(): DureBackendRequestError {
	return new DureBackendRequestError(
		// Not a refusal: agent_folder_questions_response_invalid
		"agent_folder_questions_response_invalid",
		t("ipc.dureRun.invalidResponse"),
		{ kind: "contract" },
	);
}

const text = (value: unknown): value is string => typeof value === "string" && value !== "";

/** Who asked, from the Run's recorded parent. */
function askedBy(value: unknown): FolderQuestion["askedBy"] {
	const parent = asRecord(value);
	const agentId = parent?.agentId ?? parent?.leadAgentId;
	if (text(agentId)) return { agentId };
	return text(parent?.sessionId) ? { sessionId: parent.sessionId } : null;
}

/** Null also from a backend that doesn't say. */
function scheduleOf(value: unknown): FolderQuestion["schedule"] {
	const schedule = asRecord(value);
	return text(schedule?.scheduleId) && text(schedule.name)
		? { id: schedule.scheduleId, name: schedule.name }
		: null;
}

function parseQuestion(value: unknown, server?: string): FolderQuestion {
	const entry = asRecord(value);
	if (
		!entry ||
		!text(entry.operationId) ||
		!text(entry.folder) ||
		!text(entry.providerId) ||
		!(entry.account === null || text(entry.account)) ||
		!text(entry.agentName) ||
		typeof entry.askedAtMs !== "number"
	)
		throw invalidResponse();
	return {
		...(server === undefined ? {} : { server }),
		operationId: entry.operationId,
		folder: entry.folder,
		provider: entry.providerId,
		account: entry.account,
		...(text(entry.agentId) ? { agentId: entry.agentId } : {}),
		agentName: entry.agentName,
		askedBy: askedBy(entry.parent),
		schedule: scheduleOf(entry.schedule),
		askedAtMs: entry.askedAtMs,
		accountGone: entry.accountGone === true,
		...(entry.moves === true ? { moves: true } : {}),
	};
}

/** Every question that waits here, or on `server`, oldest first. */
export async function readFolderQuestions(server?: string): Promise<readonly FolderQuestion[]> {
	const { result } = await requester(server)(
		"agent_spawn.folder_questions",
		{ schemaVersion: 1 },
		{ kind: "complete_selected_snapshot" },
	);
	if (result.schemaVersion !== 1 || !Array.isArray(result.questions)) throw invalidResponse();
	return result.questions.map((question) => parseQuestion(question, server));
}

/** Has the backend go on with a start, which it does only where the provider
 * trusts the folder now, or end it. Resolves to the start's receipt. */
export async function settleFolderQuestion(
	{ operationId, server }: Pick<FolderQuestion, "operationId" | "server">,
	outcome: "go_on" | "end",
): Promise<Record<string, unknown>> {
	const { result } = await requester(server)("agent_spawn.folder_question.settle", {
		schemaVersion: 1,
		operationId,
		outcome,
	});
	const receipt = asRecord(result.receipt);
	if (result.schemaVersion !== 1 || !receipt) throw invalidResponse();
	return receipt;
}

/** Whether a start's receipt says it waits for the person's answer. That of a
 * delegated worker has a status instead, and reads `starting` only while it waits. */
export function waitsForFolderTrust(receipt: Record<string, unknown> | undefined): boolean {
	if (receipt?.status === "starting") return true;
	return (
		receipt?.state === "retry_required" && asRecord(receipt.recovery)?.error_code === FOLDER_WAITING
	);
}

/** Listening tells the backend that this app asks the person, so a start in an
 * untrusted folder waits from then on. A server that can't take the answer has
 * no such feed for the app. */
export function subscribeFolderQuestionChanges(
	profileId: string,
	onEvent: (event: DureAgentChangeEventV1) => void,
): Promise<DureBackendFeedSubscriptionV1 | null> {
	return subscribeDureAgentChanges(
		{
			operation: "agent_spawn.folder_questions.changes.subscribe",
			capability:
				profileId === "local" ? "agent_spawn.folder_questions.v1" : "folder_trust.signed.v1",
			topic: "agent_spawn.folder_questions.changes",
			subscriptionPrefix: "folder-question-changes",
			invalidResponseCode: "agent_folder_questions_changes_response_invalid",
			invalidResponseMessage: "ipc.dureRun.invalidResponse",
			requestFailedCode: "agent_folder_questions_changes_transport_failed",
			requestFailedMessage: "ipc.dureRun.requestFailed",
		},
		profileId,
		onEvent,
	);
}

/** Records the person's Trust in the provider's own record, for this account.
 * Only the main window may. A server that goes by the Dure app on another
 * computer refuses, unless `replace`. */
export const giveFolderTrust = (
	{ operationId, server, folder, provider, account }: FolderQuestion,
	replace: boolean,
) => {
	const question = { folder, provider, account };
	return server === undefined
		? invoke<void>("folder_trust_give", { question })
		: invoke<void>("server_folder_trust_give", {
				profileId: server,
				operationId,
				question,
				replace,
			});
};

/** Trusts the projects at `folders` on `server`, for every provider that has a
 * record there: the person added them. Only the main window may. A server that
 * goes by the Dure app on another computer refuses, unless `replace`. */
export const trustServerProjects = (
	server: string,
	folders: readonly string[],
	replace = false,
) => invoke<void>("server_projects_trust", { profileId: server, folders, replace });

/** What `server` has on record about projects there, by the folders asked about.
 * One it can't tell, or that may never be trusted, is in neither list. */
export interface ServerProjectTrust {
	/** A provider there would still ask about these, each with the folder that
	 * trusting it means: a worktree's repository. */
	readonly asked: ReadonlyMap<string, string>;
	/** Every provider there trusts these. A server that doesn't say so yet names none. */
	readonly trusted: readonly string[];
}

/** The most projects a server takes in one request, as many as it can list. */
export const MAX_SERVER_PROJECTS = 128;

export async function readServerProjectTrust(
	server: string,
	folders: readonly string[],
): Promise<ServerProjectTrust> {
	const { result } = await requester(server)(
		"folder_trust.untrusted_projects",
		{ schemaVersion: 1, folders },
		{ kind: "complete_selected_snapshot" },
	);
	if (result.schemaVersion !== 1 || !Array.isArray(result.projects)) throw invalidResponse();
	const asked = new Map<string, string>();
	for (const entry of result.projects) {
		const { project, folder } = asRecord(entry) ?? {};
		if (!text(project) || !text(folder)) throw invalidResponse();
		asked.set(project, folder);
	}
	const trusted = Array.isArray(result.trusted) ? result.trusted : [];
	if (!trusted.every(text)) throw invalidResponse();
	return { asked, trusted };
}

/** What the person calls a question's provider, account and asking Agent. */
export interface FolderQuestionNames {
	readonly operationId: string;
	readonly provider: string;
	readonly account?: string;
	readonly askedBy?: string;
	/** The server it waits on, by its backend profile. None: this computer. */
	readonly server?: { readonly id: string; readonly name: string };
}

/** Names every question that waits, for the person's own paired phones. The
 * app builds the rest of what a phone shows itself. Only the main window may. */
export const nameFolderQuestions = (names: readonly FolderQuestionNames[]) =>
	invoke<void>("folder_question_names", { names });

/** What the starts came to that a phone's Trust let go on. */
export interface FolderTrustedOnPhone {
	readonly agentName: string;
	readonly folder: string;
	readonly provider: string;
	/** The phone's name in Dure. */
	readonly phone: string;
	/** The agent moves to the provider; it started long ago. */
	readonly moves?: boolean;
	/** The backend profile of the server the starts are on. None: this computer. */
	readonly server?: string;
	/** The start asked about first. None: it couldn't go on. */
	readonly receipts: readonly (Record<string, unknown> | undefined)[];
}

/** The app tells only the main window. */
export const onFolderTrustedOnPhone = (
	callback: (trusted: FolderTrustedOnPhone) => void,
): Promise<UnlistenFn> =>
	listen<unknown>("folder-trust://from-phone", ({ payload }) => {
		const told = asRecord(payload);
		if (
			text(told?.agentName) &&
			text(told.folder) &&
			text(told.provider) &&
			text(told.phone) &&
			Array.isArray(told.receipts)
		)
			callback({
				agentName: told.agentName,
				folder: told.folder,
				provider: told.provider,
				phone: told.phone,
				...(told.moves === true ? { moves: true } : {}),
				...(text(told.server) ? { server: told.server } : {}),
				receipts: told.receipts.map(asRecord),
			});
	});

/** The answers whose trust still stands, oldest first. */
export const folderTrustGiven = () => invoke<FolderTrustGrant[]>("folder_trust_given");

/** The same on `server`. Null: it takes no answers yet. */
export const serverFolderTrustGiven = (server: string) =>
	invoke<FolderTrustGrant[] | null>("server_folder_trust_given", { profileId: server });

/** Takes one of them back, here or on `server`. Only the main window may. A server
 * that goes by the Dure app on another computer refuses, unless `replace`. */
export const takeBackFolderTrust = (grant: FolderTrustGrant, server?: string, replace = false) =>
	server === undefined
		? invoke<void>("folder_trust_take_back", { grant })
		: invoke<void>("server_folder_trust_take_back", { profileId: server, grant, replace });
