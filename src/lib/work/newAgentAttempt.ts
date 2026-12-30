import {
	type AccountChoice,
	type AccountNotice,
	allowsLaunchAccountChange,
	validAccountNotice,
} from "../../../cli/lib/contracts/launch-account.mjs";
import {
	parseAgentExecutionProfileV1,
	sameAgentExecutionProfileV1,
} from "@/lib/agents/chat/agentConversationContract";
import { invalidRunReceipt } from "@/lib/ipc/dureAgentRun";
import { isDureDomainIdV1 } from "@/lib/ipc/dureProtocolIdentity";
import { hereKey, type ChosenPlace } from "../../../cli/lib/contracts/start-place.mjs";
import { cloudProblem, keptPlace, sameCloudPlace, startCloud, type CloudPlace } from "./cloudPlace";
import { validCheckouts, withCheckout } from "./newAgentCheckout";
import { t } from "@/lib/i18n";
import type { AgentStartRequestV1 } from "@/lib/ipc/dureAgentStart";
import {
	parseDureBackendRouteAuthority,
	type DureBackendRouteAuthorityV1,
} from "@/lib/ipc/dureBackendRoute";
import { asRecord, nonEmptyString } from "@/lib/payloadGuards";
import { clientStorage } from "@/lib/persistence/clientStorage";
import { inDurableTurn } from "@/lib/persistence/durableWriteCoordinator";
import { PROVIDERS } from "@/types";
import type { StartNewAgentRequest } from "./newAgentDraft";

const KEY = "dure:work-new-attempt:v1";
type AttemptStorage = Pick<Storage, "getItem" | "setItem" | "removeItem">;

export interface PreparedNewAgent {
	route: DureBackendRouteAuthorityV1;
	body: AgentStartRequestV1;
	accountNotice?: AccountNotice;
	/** Dure's one decision for a start that asked for the cloud if possible. */
	chosenPlace?: ChosenPlace;
	/** What `askCloudOffer` sends once the start is through, where only the
	 * person's choice was missing. Not read back from a kept attempt. */
	cloudOffer?: Record<string, unknown>;
}
export interface NewAgentAttempt {
	schemaVersion: 1;
	request: StartNewAgentRequest;
	prepared: PreparedNewAgent;
	/** Written before invoking start. A reload cannot prove that call ended. */
	uncertain: boolean;
	/** The second key is already in use. Deriving it again would reuse the first. */
	afterRefusal?: true;
}

/** A preview may replace only an app-selected account and must explain it.
 * Apply and recovery keep the exact profile the backend recorded. */
export function acceptLaunchAccount(
	start: PreparedNewAgent,
	result: Record<string, unknown>,
	choice: AccountChoice,
	cloud?: CloudPlace,
): PreparedNewAgent {
	const receipt = asRecord(result.receipt);
	const plan = asRecord(receipt?.plan);
	const request = asRecord(plan?.request);
	const login = parseAgentExecutionProfileV1(request?.executionProfile);
	const selected = start.body.executionProfile;
	const notice = result.accountNotice;
	if (
		result.schemaVersion !== 1 ||
		receipt?.schemaVersion !== 1 ||
		!isDureDomainIdV1(plan?.agentId) ||
		asRecord(plan?.authority)?.backendId !== start.route.backend.id ||
		request?.idempotencyKey !== start.body.idempotencyKey ||
		request?.providerId !== start.body.providerId ||
		!selected || !login ||
		(login.kind === "credential_reference" && !login.credential_generation) ||
		!sameCloudPlace(request?.worktree, cloud) ||
		(notice !== undefined && !validAccountNotice(notice, choice)) ||
		(!sameAgentExecutionProfileV1(login, selected) &&
			!allowsLaunchAccountChange(choice, notice, cloud, selected, login))
	)
		throw invalidRunReceipt();
	return {
		...start,
		body: { ...start.body, executionProfile: login },
		accountNotice: notice,
	};
}

/** Only a submitted request is kept. File bytes already belong to the saved
 * backend files; this record keeps their exact paths and display metadata. */
export function readNewAgentAttempt(
	storage: AttemptStorage = clientStorage,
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
		const chosenPlace = keptPlace(prepared?.chosenPlace);
		const nullableString = (value: unknown) =>
			value === null || typeof value === "string";
		if (
			value?.schemaVersion !== 1 ||
			typeof value.uncertain !== "boolean" ||
			(value.afterRefusal !== undefined && value.afterRefusal !== true) ||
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
			(request.folderIsRepo !== undefined &&
				typeof request.folderIsRepo !== "boolean") ||
			!validCheckouts(request.checkouts) ||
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
			(request.cloudIfPossible !== undefined && request.cloudIfPossible !== true) ||
			(request.cloudSetFor !== undefined && typeof request.cloudSetFor !== "string") ||
			(prepared?.chosenPlace !== undefined &&
				(!request.cloudIfPossible || !chosenPlace)) ||
			!sameCloudPlace(body.worktree, startCloud(request as { cloud?: CloudPlace }, chosenPlace)) ||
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
		// Kept by a version that only knew the worktree on or off. It goes in 0.4.0.
		if (request.useWorktree === false)
			Object.assign(request, withCheckout(request as unknown as StartNewAgentRequest, { kind: "own" }));
		return {
			...value,
			prepared: { route, body, accountNotice: prepared?.accountNotice, chosenPlace },
		} as unknown as NewAgentAttempt;
	} catch {
		// Never discard an unreadable pending key and silently admit a new one.
		throw new Error(t("work.new.recoveryReadFailed"));
	}
}

export const keepNewAgentAttempt = inDurableTurn(
	KEY,
	(attempt: NewAgentAttempt, storage: AttemptStorage = clientStorage) => {
		const previous = readNewAgentAttempt(storage);
		const { requestId } = attempt.request;
		// A task that the cloud refused goes on here in the same place.
		if (previous && previous.request.requestId !== requestId && hereKey(previous.request.requestId) !== requestId)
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
	(requestId: string, storage: AttemptStorage = clientStorage) => {
		if (readNewAgentAttempt(storage)?.request.requestId !== requestId) return;
		storage.removeItem(KEY);
		if (storage.getItem(KEY) !== null)
			throw new Error(t("work.new.recoverySaveFailed"));
	},
);
