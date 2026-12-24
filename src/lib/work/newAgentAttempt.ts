import { validAccountNotice, type AccountNotice } from "../../../cli/lib/contracts/launch-account.mjs";
import { cloudProblem, sameCloudPlace, type CloudPlace } from "./cloudPlace";
import { t } from "@/lib/i18n";
import type { AgentStartRequestV1 } from "@/lib/ipc/dureAgentStart";
import {
	parseDureBackendRouteAuthority,
	type DureBackendRouteAuthorityV1,
} from "@/lib/ipc/dureBackendRoute";
import { asRecord, nonEmptyString } from "@/lib/payloadGuards";
import { inDurableTurn } from "@/lib/persistence/durableWriteCoordinator";
import { PROVIDERS } from "@/types";
import type { StartNewAgentRequest } from "./newAgentDraft";

const KEY = "dure:work-new-attempt:v1";
type AttemptStorage = Pick<Storage, "getItem" | "setItem" | "removeItem">;

export interface PreparedNewAgent {
	route: DureBackendRouteAuthorityV1;
	body: AgentStartRequestV1;
	accountNotice?: AccountNotice;
}
export interface NewAgentAttempt {
	schemaVersion: 1;
	request: StartNewAgentRequest;
	prepared: PreparedNewAgent;
	/** Written before invoking start. A reload cannot prove that call ended. */
	uncertain: boolean;
}

/** Only a submitted request is kept. File bytes already belong to the saved
 * backend files; this record keeps their exact paths and display metadata. */
export function readNewAgentAttempt(
	storage: AttemptStorage = localStorage,
): NewAgentAttempt | null {
	try {
		const raw = storage.getItem(KEY);
		if (raw === null) return null;
		const value = asRecord(JSON.parse(raw));
		const request = asRecord(value?.request);
		const prepared = asRecord(value?.prepared);
		const body = asRecord(prepared?.body);
		const place = asRecord(body?.place);
		const route = parseDureBackendRouteAuthority(prepared?.route);
		const nullableString = (value: unknown) =>
			value === null || typeof value === "string";
		if (
			value?.schemaVersion !== 1 ||
			typeof value.uncertain !== "boolean" ||
			!request ||
			typeof request.requestId !== "string" ||
			!request.requestId ||
			typeof request.body !== "string" ||
			(request.accountChoice !== undefined && request.accountChoice !== "app_selected" && request.accountChoice !== "fixed") ||
			(prepared?.accountNotice !== undefined &&
				!validAccountNotice(prepared.accountNotice, request.accountChoice ?? "fixed")) ||
			!nonEmptyString(request.provider) ||
			!Object.keys(PROVIDERS).includes(request.provider) ||
			![
				request.projectId,
				request.hostId,
				request.accountId,
				request.model,
				request.effort,
				request.name,
				request.reportsTo,
			].every(nullableString) ||
			![
				"inherit",
				"require_approvals",
				"auto_edit",
				"bypass_approvals",
			].includes(String(request.permission)) ||
			(request.folderPath !== undefined &&
				typeof request.folderPath !== "string") ||
			(request.useWorktree !== undefined &&
				typeof request.useWorktree !== "boolean") ||
			!Array.isArray(request.files) ||
			!request.files.every((file) => {
				const item = asRecord(file);
				return (
					item &&
					typeof item.fileName === "string" &&
					typeof item.mediaType === "string" &&
					Number.isSafeInteger(item.bytes) &&
					Number(item.bytes) >= 0 &&
					item.dataB64 === undefined
				);
			}) ||
			!route ||
			!body ||
			body.schemaVersion !== 1 ||
			body.idempotencyKey !== request.requestId ||
			body.note !== request.body ||
			body.providerId !== request.provider ||
			!sameCloudPlace(body.worktree, request.cloud as CloudPlace | undefined) ||
			(request.cloud !== undefined &&
				(asRecord(request.cloud)?.kind !== "cloud" ||
					request.hostId !== null ||
					cloudProblem(
						request.provider as keyof typeof PROVIDERS,
						request.cloud as CloudPlace,
						request.files.length,
						place?.kind === "folder" || place?.kind === "project",
						typeof request.accountId === "string" ? request.accountId : null,
					))) ||
			!Array.isArray(body.attachments) ||
			body.attachments.length !== request.files.length ||
			!body.attachments.every(
				(path) => typeof path === "string" && path.length > 0,
			) ||
			!(
				place?.kind === "no_project" ||
				(place?.kind === "folder" && typeof place.path === "string") ||
				(place?.kind === "project" && typeof place.projectId === "string")
			)
		)
			throw new Error();
		return {
			...value,
			prepared: { route, body, accountNotice: prepared?.accountNotice },
		} as unknown as NewAgentAttempt;
	} catch {
		// Never discard an unreadable pending key and silently admit a new one.
		throw new Error(t("work.new.recoveryReadFailed"));
	}
}

export const keepNewAgentAttempt = inDurableTurn(
	KEY,
	(attempt: NewAgentAttempt, storage: AttemptStorage = localStorage) => {
		const previous = readNewAgentAttempt(storage);
		if (previous && previous.request.requestId !== attempt.request.requestId)
			throw new Error(t("work.new.startPending"));
		const serialized = JSON.stringify({
			...attempt,
			request: {
				...attempt.request,
				checkOnly: undefined,
				files: attempt.request.files.map(
					({ dataB64: _bytes, ...file }) => file,
				),
			},
		});
		try {
			storage.setItem(KEY, serialized);
			if (storage.getItem(KEY) !== serialized) throw new Error();
		} catch {
			throw new Error(t("work.new.recoverySaveFailed"));
		}
	},
);

export const forgetNewAgentAttempt = inDurableTurn(
	KEY,
	(requestId: string, storage: AttemptStorage = localStorage) => {
		if (readNewAgentAttempt(storage)?.request.requestId !== requestId) return;
		storage.removeItem(KEY);
		if (storage.getItem(KEY) !== null)
			throw new Error(t("work.new.recoverySaveFailed"));
	},
);
