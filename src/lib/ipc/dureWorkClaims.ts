// Advisory work claims and per-issue progress, read-only on desktop.
import { t } from "@/lib/i18n";
import {
	createDureBackendRequester,
	type DureBackendInvoke,
	DureBackendRequestError,
	dureBackendCapabilityMissing,
} from "@/lib/ipc/dureBackend";
import { isDureDomainIdV1 } from "@/lib/ipc/dureProtocolIdentity";
import { asRecord } from "@/lib/payloadGuards";

const CAPABILITY = "work_claim.v1";

export interface WorkClaimV1 {
	readonly repository: string;
	readonly holder: string;
	readonly sessionId?: string;
	readonly workspaceId?: string;
	readonly issue?: string;
	readonly branch?: string;
	readonly worktree?: string;
	readonly paths: readonly string[];
	readonly note?: string;
}

export interface WorkClaimRecordV1 {
	readonly schemaVersion: 1;
	readonly claim: WorkClaimV1;
	readonly claimedAtMs: number;
	readonly updatedAtMs: number;
}

export interface WorkClaimListResultV1 {
	readonly claims: readonly WorkClaimRecordV1[];
	readonly complete: boolean;
}

/** The backend predates advisory work claims. */
export function workClaimUnsupported(error: unknown): boolean {
	return dureBackendCapabilityMissing(error, CAPABILITY);
}

function requester(profileId: string, invokeCommand?: DureBackendInvoke) {
	return createDureBackendRequester({
		profileId,
		invokeCommand,
		invalidResponseCode: "work_claim_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "work_claim_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "work_claim_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
}

function invalidResponse(): DureBackendRequestError {
	return new DureBackendRequestError(
		// Not a refusal: work_claim_response_invalid
		"work_claim_response_invalid",
		t("ipc.dureRun.invalidResponse"),
		{ kind: "contract" },
	);
}

function optionalString(value: unknown): string | undefined | null {
	if (value === undefined || value === null) return undefined;
	return typeof value === "string" ? value : null;
}

function parseClaim(value: unknown): WorkClaimV1 | undefined {
	const raw = asRecord(value);
	if (
		!raw ||
		typeof raw.repository !== "string" ||
		typeof raw.holder !== "string"
	) {
		return undefined;
	}
	const sessionId = optionalString(raw.sessionId);
	const workspaceId = optionalString(raw.workspaceId);
	const issue = optionalString(raw.issue);
	const branch = optionalString(raw.branch);
	const worktree = optionalString(raw.worktree);
	const note = optionalString(raw.note);
	if (
		sessionId === null ||
		workspaceId === null ||
		issue === null ||
		branch === null ||
		worktree === null ||
		note === null
	) {
		return undefined;
	}
	const pathsRaw = raw.paths ?? [];
	if (
		!Array.isArray(pathsRaw) ||
		!pathsRaw.every((entry): entry is string => typeof entry === "string")
	) {
		return undefined;
	}
	return {
		repository: raw.repository,
		holder: raw.holder,
		...(sessionId === undefined ? {} : { sessionId }),
		...(workspaceId === undefined ? {} : { workspaceId }),
		...(issue === undefined ? {} : { issue }),
		...(branch === undefined ? {} : { branch }),
		...(worktree === undefined ? {} : { worktree }),
		paths: pathsRaw,
		...(note === undefined ? {} : { note }),
	};
}

function parseRecord(value: unknown): WorkClaimRecordV1 | undefined {
	const raw = asRecord(value);
	if (
		raw?.schemaVersion !== 1 ||
		typeof raw.claimedAtMs !== "number" ||
		typeof raw.updatedAtMs !== "number"
	) {
		return undefined;
	}
	const claim = parseClaim(raw.claim);
	if (!claim) return undefined;
	return {
		schemaVersion: 1,
		claim,
		claimedAtMs: raw.claimedAtMs,
		updatedAtMs: raw.updatedAtMs,
	};
}

/** Lists advisory work claims held on `profileId`, optionally narrowed to one
 * repository. */
export async function readWorkClaims(
	profileId: string,
	repository?: string,
	invokeCommand?: DureBackendInvoke,
): Promise<WorkClaimListResultV1> {
	const { result } = await requester(profileId, invokeCommand)(
		"work_claim.list",
		{
			schemaVersion: 1,
			...(repository === undefined ? {} : { repository }),
		},
		{ kind: "complete_selected_snapshot" },
	);
	if (
		result.schemaVersion !== 1 ||
		!Array.isArray(result.claims) ||
		typeof result.complete !== "boolean"
	) {
		throw invalidResponse();
	}
	const claims: WorkClaimRecordV1[] = [];
	for (const entry of result.claims) {
		const record = parseRecord(entry);
		if (!record) throw invalidResponse();
		claims.push(record);
	}
	return { claims, complete: result.complete };
}

const progressStates = [
	"no_worker", "waiting_for_room", "running", "in_review", "merged", "released", "unknown",
] as const;

/** Only the public evidence used by Work. The backend alone decides state. */
type ClaimEvidence =
	| { kind: "claim"; agentId: string }
	| { kind: "queued_start"; interrupted: boolean }
	| { kind: "run"; agentId: string; status: string }
	| { kind: "pull_request"; agentId: string; url: string }
	| { kind: "release"; tag: string };

export interface WorkClaimProgressV1 {
	readonly repository: string;
	readonly issue: string;
	readonly lead: string;
	readonly claimedAtMs: number;
	readonly state: (typeof progressStates)[number];
	readonly owner: string | null;
	readonly evidence: readonly ClaimEvidence[];
}

function parseEvidence(value: unknown): ClaimEvidence[] {
	const raw = asRecord(value);
	if (!raw) return [];
	const { kind, agentId, status, interrupted, url, tag } = raw;
	switch (kind) {
		case "claim":
			if (isDureDomainIdV1(agentId)) return [{ kind, agentId }];
			break;
		case "queued_start":
			if (typeof interrupted === "boolean") return [{ kind, interrupted }];
			break;
		case "run":
			if (isDureDomainIdV1(agentId) && typeof status === "string") return [{ kind, agentId, status }];
			break;
		case "pull_request":
			if (isDureDomainIdV1(agentId) && typeof url === "string") return [{ kind, agentId, url }];
			break;
		case "release":
			if (typeof tag === "string" && tag.trim()) return [{ kind, tag }];
			break;
	}
	return [];
}

function parseProgress(value: unknown): WorkClaimProgressV1 {
	const raw = asRecord(value);
	if (!raw) throw invalidResponse();
	const { repository, issue, lead, claimedAtMs, state, owner, evidence } = raw;
	if (
		typeof repository !== "string" || !repository.trim() ||
		typeof issue !== "string" || !issue.trim() ||
		!isDureDomainIdV1(lead) || (owner !== null && !isDureDomainIdV1(owner)) ||
		typeof claimedAtMs !== "number" || !Number.isFinite(claimedAtMs) ||
		typeof state !== "string" || !Array.isArray(evidence)
	) throw invalidResponse();
	return {
		repository, issue, lead, claimedAtMs, owner,
		state: progressStates.find((known) => known === state) ?? "unknown",
		evidence: evidence.flatMap(parseEvidence),
	};
}

export function workClaimProgressUnsupported(error: unknown): boolean {
	return dureBackendCapabilityMissing(error, "work_claim.progress.v1");
}

/** One snapshot for every lead on this backend, including other repositories. */
export async function readWorkClaimProgress(profileId: string, invokeCommand?: DureBackendInvoke) {
	const { result, routeAuthority } = await requester(profileId, invokeCommand)(
		"work_claim.progress", { schemaVersion: 1 }, { kind: "complete_selected_snapshot" },
	);
	if (routeAuthority.profileId !== profileId || !Array.isArray(result.items) ||
		typeof result.complete !== "boolean") throw invalidResponse();
	return { complete: result.complete, items: result.items.map(parseProgress) };
}
