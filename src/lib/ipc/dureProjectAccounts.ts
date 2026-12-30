// Per-project allowed account sets (#4643, #3734): read-only backend queries,
// main-window-only local and signed-remote writes, and main-window-only
// manual-move permits/signatures.
import { invoke } from "@tauri-apps/api/core";
import {
	createDureBackendRequester,
	type DureBackendInvoke,
	dureBackendCapabilityMissing,
} from "@/lib/ipc/dureBackend";
import {
	asRecord,
	nonEmptyString,
	nonNegativeInteger,
} from "@/lib/payloadGuards";

export const PROJECT_ACCOUNTS_CAPABILITY = "project_accounts.v1";
export const PROJECT_ACCOUNTS_SIGNED_CAPABILITY = "project_accounts.signed.v1";
export const PROJECT_ACCOUNTS_MANUAL_MOVE_CAPABILITY =
	"project_accounts.manual_move.v1";
/** Matches `PROVIDER_DEFAULT_ACCOUNT_ID_V1` in `crates/dure-app`. */
export const PROVIDER_DEFAULT_ACCOUNT_ID = "default";

export const PROJECT_ACCOUNTS_NOT_ALLOWED_CODE = "project_accounts_not_allowed";
export const PROJECT_ACCOUNTS_MOVE_WIDENS_CODE = "project_accounts_move_widens";
export const PROJECT_ACCOUNTS_UNREADABLE_CODE = "project_accounts_unreadable";
export const PROJECT_ACCOUNTS_NO_KEY_CODE = "project_accounts_no_key";
export const PROJECT_ACCOUNTS_OTHER_APP_CODE = "project_accounts_other_app";

export interface ProjectAllowedAccountV1 {
	readonly providerId: string;
	readonly accountId: string;
	readonly providerIdentity?: string | null;
}

export interface ProjectAccountsOutsideAgentV1 {
	readonly agentId: string;
	readonly displayName: string;
	readonly providerId: string;
	readonly accountId: string;
}

export interface ProjectAccountsGetResultV1 {
	readonly keptLogins?: readonly ProjectAllowedAccountV1[];
	readonly projectId: string;
	readonly restricted: boolean;
	readonly accounts: readonly ProjectAllowedAccountV1[];
	readonly outsideAgents: readonly ProjectAccountsOutsideAgentV1[];
	readonly updatedAtMs?: number;
}

export interface ProjectAccountsListEntryV1 {
	readonly projectId: string;
	readonly restricted: boolean;
	readonly accounts: readonly ProjectAllowedAccountV1[];
	readonly updatedAtMs?: number;
}

export interface ProjectAccountsUnreadableEntryV1 {
	readonly fileName: string;
	readonly error: string;
}

export interface ProjectAccountsListResultV1 {
	readonly projects: readonly ProjectAccountsListEntryV1[];
	readonly unreadable: readonly ProjectAccountsUnreadableEntryV1[];
}

export type ManualMovePermitTargetV1 =
	| {
			readonly kind: "account";
			readonly providerId: string;
			readonly accountId: string;
	  }
	| {
			readonly kind: "project";
			readonly projectId: string;
	  };

export type ProjectAccountsManualMoveOverrideV1 =
	| { readonly kind: "local_permit"; readonly token: string }
	| {
			readonly kind: "signed";
			readonly atMs: number;
			readonly key: string;
			readonly signature: string;
	  };

function readString(value: unknown): string | null {
	return nonEmptyString(value) ? value : null;
}

function parseAllowedAccount(value: unknown): ProjectAllowedAccountV1 | null {
	const rec = asRecord(value);
	const providerId = readString(rec?.providerId);
	const accountId = readString(rec?.accountId);
	if (!providerId || !accountId) return null;
	const identity = rec?.providerIdentity;
	if (
		identity !== undefined &&
		identity !== null &&
		typeof identity !== "string"
	)
		return null;
	return {
		providerId,
		accountId,
		...(typeof identity === "string" && identity
			? { providerIdentity: identity }
			: {}),
	};
}

function parseOutsideAgent(
	value: unknown,
): ProjectAccountsOutsideAgentV1 | null {
	const rec = asRecord(value);
	const agentId = readString(rec?.agentId);
	const displayName = readString(rec?.displayName);
	const providerId = readString(rec?.providerId);
	const accountId = readString(rec?.accountId);
	if (!agentId || !displayName || !providerId || !accountId) return null;
	return { agentId, displayName, providerId, accountId };
}

function invalidResponse(): never {
	// Not a refusal: client_project_accounts_response_invalid
	throw new Error("client_project_accounts_response_invalid");
}

function requester(profileId: string, invokeCommand?: DureBackendInvoke) {
	return createDureBackendRequester({
		profileId,
		invokeCommand,
		invalidResponseCode: "client_project_accounts_response_invalid",
		invalidResponseMessage: "settings.projectAccounts.loadFailed",
		backendChangedCode: "client_project_accounts_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "client_project_accounts_failed",
		requestFailedMessage: "settings.projectAccounts.loadFailed",
	});
}

/** Reads one project's allowed accounts and outside running agents. Returns
 * `null` when the backend predates `project_accounts.v1`. */
export async function readProjectAccounts(
	profileId: string,
	projectId: string,
	invokeCommand?: DureBackendInvoke,
): Promise<ProjectAccountsGetResultV1 | null> {
	try {
		const { result } = await requester(profileId, invokeCommand)(
			"project_accounts.get",
			{ schemaVersion: 1, projectId },
			{ kind: "complete_selected_snapshot" },
		);
		if (
			result.schemaVersion !== 1 ||
			typeof result.projectId !== "string" ||
			typeof result.restricted !== "boolean" ||
			!Array.isArray(result.accounts) ||
			!Array.isArray(result.outsideAgents)
		) {
			invalidResponse();
		}
		const accounts: ProjectAllowedAccountV1[] = [];
		for (const entry of result.accounts) {
			const parsed = parseAllowedAccount(entry);
			if (!parsed) invalidResponse();
			accounts.push(parsed);
		}
		const outsideAgents: ProjectAccountsOutsideAgentV1[] = [];
		for (const entry of result.outsideAgents) {
			const parsed = parseOutsideAgent(entry);
			if (!parsed) invalidResponse();
			outsideAgents.push(parsed);
		}
		const keptLogins: ProjectAllowedAccountV1[] = [];
		if (result.keptLogins !== undefined) {
			if (!Array.isArray(result.keptLogins)) invalidResponse();
			for (const value of result.keptLogins) {
				const account = parseAllowedAccount(value);
				if (!account) invalidResponse();
				keptLogins.push(account);
			}
		}
		return {
			...(keptLogins.length ? { keptLogins } : {}),
			projectId: result.projectId,
			restricted: result.restricted,
			accounts,
			outsideAgents,
			...(nonNegativeInteger(result.updatedAtMs)
				? { updatedAtMs: result.updatedAtMs }
				: {}),
		};
	} catch (error) {
		if (dureBackendCapabilityMissing(error, PROJECT_ACCOUNTS_CAPABILITY))
			return null;
		throw error;
	}
}

/** Lists all restricted project account sets and unreadable record files on a
 * backend. Returns `null` when the backend predates `project_accounts.v1`. */
export async function listProjectAccounts(
	profileId: string,
	invokeCommand?: DureBackendInvoke,
): Promise<ProjectAccountsListResultV1 | null> {
	try {
		const { result } = await requester(profileId, invokeCommand)(
			"project_accounts.list",
			{ schemaVersion: 1 },
			{ kind: "complete_selected_snapshot" },
		);
		if (
			result.schemaVersion !== 1 ||
			!Array.isArray(result.projects) ||
			!Array.isArray(result.unreadable)
		) {
			invalidResponse();
		}
		const projects: ProjectAccountsListEntryV1[] = [];
		for (const entry of result.projects) {
			const rec = asRecord(entry);
			const projectId = readString(rec?.projectId);
			if (
				!projectId ||
				typeof rec?.restricted !== "boolean" ||
				!Array.isArray(rec?.accounts)
			) {
				invalidResponse();
			}
			const accounts: ProjectAllowedAccountV1[] = [];
			for (const item of rec.accounts) {
				const parsed = parseAllowedAccount(item);
				if (!parsed) invalidResponse();
				accounts.push(parsed);
			}
			projects.push({
				projectId,
				restricted: rec.restricted,
				accounts,
				...(nonNegativeInteger(rec.updatedAtMs)
					? { updatedAtMs: rec.updatedAtMs }
					: {}),
			});
		}
		const unreadable: ProjectAccountsUnreadableEntryV1[] = [];
		for (const entry of result.unreadable) {
			const rec = asRecord(entry);
			if (typeof rec?.fileName !== "string" || typeof rec?.error !== "string")
				continue;
			unreadable.push({ fileName: rec.fileName, error: rec.error });
		}
		return { projects, unreadable };
	} catch (error) {
		if (dureBackendCapabilityMissing(error, PROJECT_ACCOUNTS_CAPABILITY))
			return null;
		throw error;
	}
}

/** Main-window-only write of a project's allowed accounts (direct private file
 * locally; app-key signed request on a remote server). */
export async function saveProjectAccounts(
	profileId: string,
	projectId: string,
	accounts: readonly ProjectAllowedAccountV1[],
	replace = false,
): Promise<void> {
	const normalized = accounts.map((a) => ({
		providerId: a.providerId,
		accountId: a.accountId,
		...(a.providerIdentity ? { providerIdentity: a.providerIdentity } : {}),
	}));
	if (profileId === "local") {
		await invoke<void>("project_accounts_set", {
			projectId,
			accounts: normalized,
		});
		return;
	}
	await invoke<unknown>("server_project_accounts_set", {
		profileId,
		projectId,
		accounts: normalized,
		replace,
	});
}

/** Main-window-only removal of a project's allowed account restriction
 * (returning the project to "Any account"). */
export async function clearProjectAccounts(
	profileId: string,
	projectId: string,
	replace = false,
): Promise<void> {
	if (profileId === "local") {
		await invoke<boolean>("project_accounts_clear", { projectId });
		return;
	}
	await invoke<unknown>("server_project_accounts_clear", {
		profileId,
		projectId,
		replace,
	});
}

/** Main-window-only authorization for one exact manual move outside a
 * project's allowed account set (local one-time private permit on this
 * computer, or app-key signed proof on a remote server). */
export async function authorizeManualMoveOutsideProjectAccounts(
	profileId: string,
	agentId: string,
	target: ManualMovePermitTargetV1,
	options?: { readonly installKey?: boolean; readonly replace?: boolean },
): Promise<ProjectAccountsManualMoveOverrideV1> {
	if (profileId === "local") {
		const token = await invoke<string>("project_accounts_allow_manual_move", {
			agentId,
			target,
		});
		return { kind: "local_permit", token };
	}
	const signed = await invoke<{
		atMs: number;
		key: string;
		signature: string;
	}>("server_project_accounts_sign_move", {
		profileId,
		agentId,
		target,
		installKey: options?.installKey ?? false,
		replace: options?.replace ?? false,
	});
	return {
		kind: "signed",
		atMs: signed.atMs,
		key: signed.key,
		signature: signed.signature,
	};
}

/** Extracts the backend/client error code from a thrown error, unwrapping
 * `AccountSwitchFailure.refusal` when present. */
export function errorCodeOf(error: unknown): string | undefined {
	if (!error || typeof error !== "object") return undefined;
	const rec = error as { code?: unknown; refusal?: { code?: unknown } };
	if (typeof rec.code === "string" && rec.code) return rec.code;
	if (typeof rec.refusal?.code === "string" && rec.refusal.code)
		return rec.refusal.code;
	return undefined;
}

/** True when the backend refused an account switch or project move because
 * the account is outside the project's allowed account set. */
export function isProjectAccountsNotAllowed(error: unknown): boolean {
	if (errorCodeOf(error) === PROJECT_ACCOUNTS_NOT_ALLOWED_CODE) return true;
	return (
		error instanceof Error &&
		/\bproject_accounts_not_allowed\b/.test(error.message)
	);
}

/** True when a project's account-set record on disk cannot be read. */
export function isProjectAccountsUnreadable(error: unknown): boolean {
	if (errorCodeOf(error) === PROJECT_ACCOUNTS_UNREADABLE_CODE) return true;
	return (
		error instanceof Error &&
		/\bproject_accounts_unreadable\b/.test(error.message)
	);
}

/** True when the backend refused a project move because the target project
 * allows more accounts than the agent's current project. */
export function isProjectAccountsMoveWidens(error: unknown): boolean {
	return errorCodeOf(error) === PROJECT_ACCOUNTS_MOVE_WIDENS_CODE;
}

/** True when a remote server refused a signed request because no app key has
 * been installed on that server yet. */
export function isProjectAccountsNoKey(error: unknown): boolean {
	if (errorCodeOf(error) === PROJECT_ACCOUNTS_NO_KEY_CODE) return true;
	return (
		error instanceof Error &&
		error.message.includes(PROJECT_ACCOUNTS_NO_KEY_CODE)
	);
}

/** Authorizes one manual move outside a project's allowed account set from the
 * main window and runs `run(override)`. On a remote server that does not yet
 * have this app's key installed (`project_accounts_no_key`), installs the key
 * once and retries `run`. */
export async function runWithManualMoveOverride<T>(
	profileId: string,
	agentId: string,
	target: ManualMovePermitTargetV1,
	run: (override: ProjectAccountsManualMoveOverrideV1) => Promise<T>,
	options?: { readonly replace?: boolean },
): Promise<T> {
	const override = await authorizeManualMoveOutsideProjectAccounts(
		profileId,
		agentId,
		target,
		{ replace: options?.replace },
	);
	try {
		return await run(override);
	} catch (error) {
		if (
			profileId !== "local" &&
			!options?.replace &&
			isProjectAccountsNoKey(error)
		) {
			const installed = await authorizeManualMoveOutsideProjectAccounts(
				profileId,
				agentId,
				target,
				{ installKey: true },
			);
			return await run(installed);
		}
		throw error;
	}
}

/** True when a remote server refused a project-accounts write or manual move
 * because it goes by another computer's Dure app key. */
export function projectAccountsGoesByOtherApp(error: unknown): boolean {
	if (!error || typeof error !== "object") return false;
	const rec = error as {
		code?: unknown;
		message?: unknown;
		refusal?: { code?: unknown };
	};
	return (
		rec.code === PROJECT_ACCOUNTS_OTHER_APP_CODE ||
		rec.refusal?.code === PROJECT_ACCOUNTS_OTHER_APP_CODE ||
		(typeof rec.message === "string" &&
			rec.message.includes(PROJECT_ACCOUNTS_OTHER_APP_CODE))
	);
}

export interface AccountKeepRecord {
	readonly account: ProjectAllowedAccountV1;
	readonly projectIds: readonly string[];
}
interface AccountUse extends ProjectAllowedAccountV1 {
	readonly projectId: string;
	readonly name: string;
}
/** `account` is absent when no registered login has this file's name. */
interface UnreadableAccountKeep extends ProjectAccountsUnreadableEntryV1 {
	readonly account?: ProjectAllowedAccountV1;
}
export interface AccountKeeps {
	readonly records: readonly AccountKeepRecord[];
	readonly unreadable: readonly UnreadableAccountKeep[];
	readonly agents: readonly AccountUse[];
	readonly schedules: readonly AccountUse[];
}

export async function listAccountKeeps(
	profileId: string,
	invokeCommand?: DureBackendInvoke,
): Promise<AccountKeeps | null> {
	try {
		const { result } = await requester(profileId, invokeCommand)(
			"account_keeps.list",
			{ schemaVersion: 1 },
			{ kind: "complete_selected_snapshot" },
		);
		if (
			result.schemaVersion !== 1 ||
			!Array.isArray(result.records) ||
			!Array.isArray(result.unreadable)
		)
			invalidResponse();
		const records = result.records.map((value: unknown) => {
			const r = asRecord(value);
			const account = parseAllowedAccount(r?.account);
			if (
				!account ||
				!Array.isArray(r?.projectIds) ||
				!r.projectIds.length ||
				!r.projectIds.every(nonEmptyString)
			)
				invalidResponse();
			return { account, projectIds: r.projectIds };
		});
		const uses = (items: unknown): AccountUse[] => {
			if (!Array.isArray(items)) invalidResponse();
			return items.map((item: unknown) => {
				const r = asRecord(item);
				const account = parseAllowedAccount(item);
				if (
					!account ||
					!nonEmptyString(r?.projectId) ||
					!nonEmptyString(r?.name)
				)
					invalidResponse();
				return { ...account, projectId: r.projectId, name: r.name };
			});
		};
		const unreadable = result.unreadable.map((value: unknown) => {
			const r = asRecord(value);
			if (typeof r?.fileName !== "string" || typeof r.error !== "string")
				invalidResponse();
			const account = parseAllowedAccount(r.account);
			return {
				fileName: r.fileName,
				error: r.error,
				...(account && { account }),
			};
		});
		return {
			records,
			unreadable,
			agents: uses(result.agents),
			schedules: uses(result.schedules),
		};
	} catch (error) {
		if (dureBackendCapabilityMissing(error, "account_keeps.v1")) return null;
		throw error;
	}
}

export async function saveAccountKeep(
	profileId: string,
	account: ProjectAllowedAccountV1,
	projectIds: readonly string[],
	replace = false,
) {
	const body = {
		account: {
			providerId: account.providerId,
			accountId: account.accountId,
			...(account.providerIdentity
				? { providerIdentity: account.providerIdentity }
				: {}),
		},
		projectIds,
	};
	if (profileId === "local") await invoke<void>("account_keep_set", body);
	else
		await invoke<void>("server_account_keep_set", {
			...body,
			profileId,
			replace,
		});
}

export function keptForProjects(error: unknown): string | undefined {
	const cause = asRecord(error);
	const refusal = asRecord(cause?.refusal) ?? cause;
	const names = asRecord(refusal?.details)?.keptFor;
	return Array.isArray(names) && names.length && names.every(nonEmptyString)
		? names.join(", ")
		: undefined;
}
