/** The phone's closed adapter for agent_spawn.start.v1; no launch fallback. */
import { isShutdownProvider } from "@/lib/agents/providerCatalog";
import { keptNote, startSettled } from "@/lib/work/startOutcome";

export const NEW_CAPABILITY = "agent_spawn.start.v1";
export const NEW_DRAFT_KEY = "dure.phone.new.v1";
/** The provider New last started an agent with, by computer. */
const NEW_PROVIDERS_KEY = "dure.phone.new.providers.v1";
const NEW_REQUEST_LIMIT = 256 * 1024;

export type NewPlace =
	| { kind: "no_project" }
	| { kind: "project"; projectId: string }
	| { kind: "folder"; path: string };
type ExecutionProfile =
	| { kind: "provider_default" }
	| {
			kind: "credential_reference";
			reference_id: string;
			credential_generation?: string | null;
	  };
export interface NewInput {
	schemaVersion: 1;
	idempotencyKey: string;
	note: string;
	place: NewPlace;
	name?: string;
	providerId?: string;
	executionProfile?: ExecutionProfile;
	model?: string;
	effort?: string;
	permissionOverride?: "require_approvals" | "auto_edit" | "bypass_approvals";
	/** Identity only. The hub constructs the backend's Run parent claim. */
	parentClaim?: { agentId: string };
	/** The phone named the cloud, so the computer may send the task there. */
	cloudIfChosen?: true;
	/** The key of the start that the cloud refused, whose task this one takes. */
	insteadOf?: string;
}
export type NewDraft = Omit<NewInput, "schemaVersion" | "idempotencyKey" | "cloudIfChosen"> & {
	hubId: string;
	placeLabel?: string;
	/** The person keeps this one task on the computer. */
	here?: true;
	/** True when Dure auto-picked `executionProfile` to satisfy a project's
	 * allowed account set, so moving to a place that allows Inherited returns
	 * to Inherited instead of carrying the client account along. */
	autoAccount?: true;
};
export interface NewResult {
	schemaVersion: 1;
	receipt: null | {
		operationId?: string;
		state: string;
		recovery?: {
			kind: string;
			stage?: string;
			/** Null while no reason is recorded. */
			error_code?: string | null;
			error_detail?: string;
		};
		terminalCode?: string | null;
		plan: {
			agentId: string;
			request: { agentName: string; providerId?: string; worktree?: unknown };
		};
		[key: string]: unknown;
	};
	place: null | {
		kind: "project" | "no_project";
		path: string;
		projectId?: string;
	};
	conversation: null | { conversation: string; seq: number };
	/** Why Dure weighed the account; absent from an older computer. */
	accountNotice?: LaunchNotice;
	/** Where Dure sent the task; only a start that named the cloud gets it. */
	placeNotice?: PlaceNotice;
	/** Why the cloud surely has nothing of the task. */
	cloudRefused?: string;
}
/** The place the computer chose at Send, with the account's own name. */
export interface PlaceNotice {
	kind: string;
	why?: { reason: string; kind?: string; line?: number; code?: string; files?: number; commits?: number; name?: string };
	account?: string;
	leftPercent?: number;
	resetsAtMs?: number;
	/** `owner/name` that the person chose the cloud for. */
	setFor?: string;
}
/** An account Dure chose has its `name`; other reasons than `first` say no numbers. */
export interface LaunchNotice {
	reason: string;
	leftPercent?: number;
	resetsAtMs?: number;
	name?: string;
}
export interface NewFailure {
	code: string;
	message: string;
	details?: unknown;
	disposition: "unassigned" | "stale_generation" | "retry_same" | "terminal";
}
export type NewAnswer<T> = { hub_agent_spawn_version: 1 } & (
	| { result: T }
	| { error: NewFailure }
);
export interface NewOffer {
	schemaVersion: 1;
	projects: { projectId: string; name: string; pathHint: string }[];
	/** The projects whose tasks use this provider's cloud when possible. */
	cloudProjects?: string[];
	/** Per-project allowed account IDs (or unreadable marker) for the chosen provider. */
	projectAccounts?: Record<
		string,
		{
			allowed?: string[];
			unreadable?: boolean;
			/** False: no set of its own, only accounts others keep are missing. */
			restricted?: boolean;
			/** The accounts missing for a keep, with the names of its projects. */
			keptAccounts?: { accountId: string; keptFor: string[] }[];
		}
	>;
	agents: {
		agentId: string;
		name: string;
		projectId?: string;
		current: boolean;
		leads: boolean;
	}[];
	providers: { providerId: string; label: string }[];
	accounts: {
		label: string;
		executionProfile: ExecutionProfile;
		availability?: string;
		usage?: string;
		signedOut?: { sinceMs?: number | null; lastSeen?: string | null };
		loginExpiresAtMs?: number | null;
	}[];
	models: { id: string; label: string }[];
	efforts: string[];
	/** The provider's questions appear only in its own terminal. */
	commandApprovalInTerminal?: boolean;
	/** Absent on computers predating provider-specific permission offers. */
	commandApproval?: "asks" | "does_not_ask" | "unknown";
	permissions: NonNullable<NewInput["permissionOverride"]>[];
	/** Absent fields mean inherited. Only backend owners supply defaults. */
	defaults: Partial<
		Pick<
			NewInput,
			| "providerId"
			| "executionProfile"
			| "model"
			| "effort"
			| "permissionOverride"
		>
	>;
	truncated: boolean;
}
export interface NewComputer {
	id: string;
	label: string;
	/** A server, whose questions no phone shows. */
	server?: boolean;
	reachable: boolean;
	offered: boolean;
}
export interface NewAttempt {
	hubId: string;
	input: NewInput;
	result?: NewResult;
	/** Set before sending; a later response cannot clear earlier uncertainty. */
	uncertain?: boolean;
	/** A terminal response to this exact start, never an offer/status error. */
	refusal?: NewFailure;
}
export interface KeptNew {
	version: 1;
	draft: NewDraft;
	attempt?: NewAttempt;
	offer?: { hubId: string; selection: string; value: NewOffer };
}

/** Nothing written yet, to a new agent on this computer, in `project` if any. */
export function emptyNew(
	hubId: string,
	project: { projectId?: string; projectName?: string } = {},
): KeptNew {
	const { projectId, projectName } = project;
	return {
		version: 1,
		draft: {
			hubId,
			placeLabel: projectName,
			note: "",
			place: projectId ? { kind: "project", projectId } : { kind: "no_project" },
		},
	};
}

export function keepNew(
	storage: Pick<Storage, "setItem">,
	kept: KeptNew,
): void {
	// Failure must reach the UI before any network mutation is allowed.
	storage.setItem(NEW_DRAFT_KEY, JSON.stringify(kept));
}

export function readNew(
	storage: Pick<Storage, "getItem">,
): KeptNew | undefined {
	const raw = storage.getItem(NEW_DRAFT_KEY);
	if (!raw) return undefined;
	const kept = JSON.parse(raw) as KeptNew;
	if (
		kept.version !== 1 ||
		typeof kept.draft?.note !== "string" ||
		typeof kept.draft.hubId !== "string" ||
		!kept.draft.place ||
		(kept.attempt &&
			(!kept.attempt.input?.idempotencyKey ||
				kept.attempt.input.schemaVersion !== 1))
	) {
		throw new Error("The saved New note could not be read");
	}
	return kept;
}

export function freezeNew(draft: NewDraft, key: string, cloudIfChosen?: true): NewAttempt {
	const { hubId, placeLabel: _placeLabel, here: _here, autoAccount: _autoAccount, ...values } = draft;
	// Snapshot by value: later edits can never change what this key means.
	const input: NewInput = JSON.parse(
		JSON.stringify({ schemaVersion: 1, idempotencyKey: key, ...values, cloudIfChosen }),
	);
	if (
		new TextEncoder().encode(JSON.stringify(input)).byteLength >
		NEW_REQUEST_LIMIT
	) {
		throw new Error("new.tooLarge");
	}
	return { hubId, input, uncertain: false };
}

const RUN_SETTINGS = [
	"providerId",
	"executionProfile",
	"model",
	"effort",
	"permissionOverride",
] as const;
type RunSetting = (typeof RUN_SETTINGS)[number];

/** The run settings `draft` sets apart from the computer's own defaults, provider first. */
export function changedRunSettings(
	draft: NewDraft,
	defaults: NewOffer["defaults"],
): RunSetting[] {
	return RUN_SETTINGS.filter(
		(key) =>
			draft[key] !== undefined &&
			JSON.stringify(draft[key]) !== JSON.stringify(defaults[key]),
	);
}

/** A paired computer or cached offer can predate a service shutdown. Keep
 * providers from newer computers that this phone has never heard of. */
export function activeOffer(offer: NewOffer): NewOffer {
	return {
		...offer,
		providers: offer.providers.filter(({ providerId }) => !isShutdownProvider(providerId)),
		defaults: isShutdownProvider(offer.defaults.providerId) ? {} : offer.defaults,
	};
}

/**
 * The provider a New starts with, so Send never waits on a choice: the one New
 * last used on this computer, else the computer's default, else the first it
 * offers. Undefined only when the computer offers none.
 */
export function preselectProvider(
	offer: NewOffer,
	lastUsed: string | undefined,
): string | undefined {
	const offered = offer.providers.some(
		({ providerId }) => providerId === lastUsed,
	);
	return (
		(offered ? lastUsed : undefined) ??
		offer.defaults.providerId ??
		offer.providers[0]?.providerId
	);
}

function readProviders(
	storage: Pick<Storage, "getItem">,
): Record<string, unknown> {
	try {
		const kept: unknown = JSON.parse(
			storage.getItem(NEW_PROVIDERS_KEY) ?? "{}",
		);
		return kept && typeof kept === "object" && !Array.isArray(kept)
			? (kept as Record<string, unknown>)
			: {};
	} catch {
		return {};
	}
}

export function lastNewProvider(
	storage: Pick<Storage, "getItem">,
	hubId: string,
): string | undefined {
	const providerId = readProviders(storage)[hubId];
	return typeof providerId === "string" ? providerId : undefined;
}

export function rememberNewProvider(
	storage: Pick<Storage, "getItem" | "setItem">,
	hubId: string,
	providerId: string,
): void {
	try {
		storage.setItem(
			NEW_PROVIDERS_KEY,
			JSON.stringify({ ...readProviders(storage), [hubId]: providerId }),
		);
	} catch {
		// Only a preference: the next New starts from the computer's default.
	}
}

export function currentLead(
	offer: NewOffer | undefined,
	place: NewPlace,
): NewOffer["agents"][number] | undefined {
	if (place.kind !== "project" || offer?.truncated) return undefined;
	const leads =
		offer?.agents.filter(
			(agent) =>
				agent.projectId === place.projectId && agent.current && agent.leads,
		) ?? [];
	return leads.length === 1 ? leads[0] : undefined;
}

/** The computer works on the start now. */
export function inProgress({ state }: { state: string }): boolean {
	return state === "applying" || state === "ready_to_succeed";
}

/** New can open the start's conversation, by the rule the desktop's New uses. */
export function finished(result: NewResult): boolean {
	return startSettled(result) && keptNote(result) !== undefined;
}

/** Whoever removed the agent ended its Run, so this key starts nothing more. */
export function removed(result: NewResult): boolean {
	return result.receipt?.state === "failed";
}

export type NewStatus = (
	hubId: string,
	input: { schemaVersion: 1; idempotencyKey: string; includeStart: true },
) => Promise<NewAnswer<NewResult>>;

export function askStatus(
	{ hubId, input }: NewAttempt,
	status: NewStatus,
): Promise<NewAnswer<NewResult>> {
	return status(hubId, {
		schemaVersion: 1,
		idempotencyKey: input.idempotencyKey,
		includeStart: true,
	});
}

/** Reconcile first after an unknown result or restart; only the frozen request can be replayed. */
export async function recoverNew(
	attempt: NewAttempt,
	ports: {
		status(
			hubId: string,
			input: { schemaVersion: 1; idempotencyKey: string; includeStart: true },
		): Promise<NewAnswer<NewResult>>;
		start(hubId: string, input: NewInput): Promise<NewAnswer<NewResult>>;
	},
): Promise<NewAnswer<NewResult>> {
	// Any other kept answer can be out of date: a delivery may have ended since.
	if (attempt.result?.receipt?.state === "succeeded" && finished(attempt.result))
		return { hub_agent_spawn_version: 1, result: attempt.result };
	const status = await askStatus(attempt, ports.status);
	if (
		"error" in status ||
		isShutdownProvider(attempt.input.providerId) ||
		(status.result.receipt && !inProgress(status.result.receipt))
	)
		return status;
	if (!status.result.receipt && attempt.uncertain === false && attempt.refusal)
		return { hub_agent_spawn_version: 1, error: attempt.refusal };
	const started = await ports.start(attempt.hubId, attempt.input);
	// The computer went on with this start meanwhile, and says how it ended.
	return "error" in started && started.error.code === "agent_spawn_revision_conflict"
		? askStatus(attempt, ports.status)
		: started;
}
