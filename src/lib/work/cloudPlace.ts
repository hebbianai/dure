import { cloudTurnFailure } from "@/lib/agents/chat/turnFailureReason";
import { resolveText, t } from "@/lib/i18n";
import backendIdentity from "../../../cli/lib/control-plane-build-identity.json";
import {
	CLOUD_ENVIRONMENTS,
	cloudChoices,
	type CloudChoices,
} from "../../../cli/lib/contracts/cloud-environments.mjs";
import { PRIVATE_TASK, chosenPlace, type ChosenPlace } from "../../../cli/lib/contracts/start-place.mjs";
import {
	createDureBackendRequester,
	DureBackendRequestError,
	dureBackendCapabilityMissing,
	dureBackendRefused,
} from "@/lib/ipc/dureBackend";
import { asRecord, positiveInteger } from "@/lib/payloadGuards";
import { readAgentRun, readRunLaunch } from "@/lib/ipc/dureRunLaunch";
import type { Provider } from "@/types";
import { validCloudEnvironment } from "../../../cli/lib/contracts/agent-spawn-worktree.mjs";

export type { CloudChoices };

// The saved ID is opaque. Its scope, when present, belongs to the ID.
interface CloudProvider {
	name: string;
	/** What a sentence calls it, where that isn't its name. */
	calledIn?(): string;
	reviewIn: string;
	review(): string;
	checkoutRequired?(): string;
	environments?: { setup: string; settings: string };
	externalSetup?: { url: string; label(): string };
	requiresProject?: boolean;
	/** Whether Dure can tell if a task can run there ("if possible"). */
	decidable?: true;
	writerCapability?: string;
	validId(id: string): boolean;
	failure(code: string, detail?: string | null): string | undefined;
}

const adapters: Partial<Record<Provider, CloudProvider>> = {
	antigravity: {
		name: "Antigravity Remote",
		reviewIn: "Antigravity",
		review: () => t("work.cloud.remoteReview"),
		checkoutRequired: () => t("work.cloud.remoteFolder"),
		requiresProject: true,
		writerCapability: "agent_spawn.cloud_antigravity.v1",
		validId: (id) => validCloudEnvironment("antigravity", id),
		failure(code) {
			switch (code) {
				case "cloud_remote_login":
					return t("work.cloud.remoteLogin");
				case "cloud_environment_invalid":
					return t("work.cloud.remoteId");
				case "cloud_remote_cli":
					return t("work.cloud.remoteInstall");
				case "cloud_owner_required":
					return t("work.cloud.remote.waiting_owner");
				case "agent_conversation_turn_unconfirmed":
					return t("work.cloud.remote.unconfirmed");
			}
		},
	},
	claude: {
		name: "Claude Cloud",
		calledIn: () => t("settings.cloudUse.claude"),
		decidable: true,
		externalSetup: {
			url: "https://claude.ai/code",
			label: () => t("work.cloud.claudeSetup"),
		},
		review: () => t("work.cloud.claudeReview"),
		checkoutRequired: () => t("work.cloud.claudeCheckout"),
		reviewIn: "Claude",
		validId: () => false,
		failure(code) {
			switch (code) {
				case "cloud_claude_missing":
				case "cloud_claude_old":
					return t("work.cloud.claudeInstall");
				case "cloud_claude_checkout":
					return t("work.cloud.claudeCheckout");
				case "cloud_claude_github":
					return t("work.cloud.claudeGitHub");
				case "cloud_claude_trust":
					return t("work.cloud.claudeTrust");
				case "cloud_claude_login":
					return t("work.cloud.claudeLogin");
				case "agent_conversation_turn_unconfirmed":
					return t("work.cloud.claudeUnconfirmed");
			}
		},
	},
	codex: {
		name: "Codex Cloud",
		decidable: true,
		reviewIn: "Codex",
		review() {
			return t("work.cloud.review", {
				name: this.name,
				provider: this.reviewIn,
			});
		},
		failure(code, detail) {
			// Beside a failed turn this code's words are only the next step. A
			// failed start has no such line, so it keeps the start's own.
			const failure = code === "cloud_turn_failed" ? undefined : cloudTurnFailure(code, detail);
			if (failure) return resolveText(failure);
		},
		environments: {
			setup: "https://chatgpt.com/cloud-environments/new",
			settings: "codex://settings",
		},
		validId: (id) => validCloudEnvironment("codex", id),
	},
};

export function cloudProvider(provider: Provider) {
	return adapters[provider];
}

// Readers still recognize an existing Run when this build cannot start one.
export function cloudWriter(
	provider: Provider,
	capabilities: readonly string[] = backendIdentity.identity.capabilities,
) {
	const adapter = cloudProvider(provider);
	if (
		adapter?.writerCapability &&
		!capabilities.includes(adapter.writerCapability)
	)
		return;
	return adapter;
}

/** The providers whose clouds "Always for owner/name" names and covers. */
export const CLOUDS_IN_USE: readonly Provider[] = ["codex", "claude"];

export interface CloudPlace {
	kind: "cloud";
	environmentId?: string;
}

/** The cloud a start goes to: the one the person picked or Dure chose. */
export function startCloud(
	request: { cloud?: CloudPlace },
	chosen: ChosenPlace | undefined,
): CloudPlace | undefined {
	if (chosen?.kind !== "cloud") return request.cloud;
	const { environmentId } = chosen;
	return { kind: "cloud", ...(environmentId === undefined ? {} : { environmentId }) };
}

/** A kept attempt's place, as this build reads it. */
export const keptPlace = (value: unknown) =>
	chosenPlace({ schemaVersion: 1, destination: value });

export function cloudProblem(
	provider: Provider,
	place: CloudPlace | undefined,
	fileCount: number,
	hasFolder: boolean,
	accountId?: string | null,
) {
	if (!place) return;
	const cloud = cloudProvider(provider);
	if (cloud?.requiresProject) {
		if (!accountId) return t("work.cloud.remoteLogin");
		if (!place.environmentId || !cloud.validId(place.environmentId))
			return t("work.cloud.remoteId");
	}
	if (
		!cloud ||
		(place.environmentId !== undefined && !cloud.validId(place.environmentId))
	)
		return t("work.cloud.invalidId");
	if (fileCount) return t("work.cloud.textOnly");
	if (!hasFolder) return cloud.checkoutRequired?.();
}

export function sameCloudPlace(value: unknown, place?: CloudPlace) {
	const actual = value as Partial<CloudPlace> | null;
	if (!place) return actual?.kind !== "cloud";
	return (
		actual?.kind === "cloud" && actual.environmentId === place.environmentId
	);
}

const localRequester = () =>
	createDureBackendRequester({
		profileId: "local",
		invalidResponseCode: "agent_run_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "agent_run_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "agent_run_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});

/** Asks this computer's backend whether the cloud can run a task; undefined
 * when this build can't read its answer. */
export async function chooseCloudPlace(
	body: Record<string, unknown>,
): Promise<ChosenPlace | undefined> {
	try {
		return chosenPlace((await localRequester()("agent_spawn.choose_place", body)).result);
	} catch (cause) {
		if (body.note === undefined || !dureBackendCapabilityMissing(cause, PRIVATE_TASK)) throw cause;
		const { note: _note, ...older } = body;
		return chooseCloudPlace(older);
	}
}

async function privateTaskRefusal(body: Record<string, unknown>) {
	try {
		await localRequester()("agent_spawn.choose_place", { ...body, checkOnly: true, onlyIfChosen: false });
	} catch (cause) {
		if (cause instanceof DureBackendRequestError && cause.code === "cloud_task_private") return cause;
	}
}

/** A cloud pick is checked before New writes its pending start to storage. The
 * start checks the task itself, so a check without an answer stops nothing. */
export async function checkCloudTask(body: Record<string, unknown>): Promise<void> {
	const refusal = await privateTaskRefusal(body);
	if (refusal) throw refusal;
}

/** A private detail as both New and a teammate's answer can name it.
 * Only the known kind and a one-based line may reach the owner. */
export function privateFindingNotice(value: unknown) {
	const { kind, line } = asRecord(value) ?? {};
	if (!positiveInteger(line)) return;
	switch (kind) {
		case "home_path":
		case "email":
		case "login":
		case "private_host":
		case "key":
		case "project_rule":
			return { kind, line, text: t(`work.place.why.${kind}`, { line }) } as const;
	}
}

export type PrivateFindingNotice = NonNullable<ReturnType<typeof privateFindingNotice>>;

/** A local read only. The check requires a provider and key even without
 * a start. No project means nothing is exempted as already published. */
export async function privateAnswerFindings(note: string): Promise<PrivateFindingNotice[]> {
	const refusal = await privateTaskRefusal({
		schemaVersion: 1, idempotencyKey: "work-teammate-answer", providerId: "work",
		executionProfile: { kind: "provider_default" }, accountFixed: false,
		place: { kind: "no_project" }, note,
	});
	const findings = refusal?.details?.findings;
	return Array.isArray(findings) ? findings.flatMap((value) => privateFindingNotice(value) ?? []) : [];
}

export interface CloudChoice {
	/** `owner/name` on GitHub. */
	repository: string;
	/** The providers whose clouds its tasks use when possible. */
	clouds: readonly string[];
}

/** What the person chose for the project at `place`, as it is now; undefined
 * for one that isn't on GitHub, and from a backend that can't say. */
export async function readCloudChoice(place: unknown): Promise<CloudChoice | undefined> {
	try {
		const { result } = await localRequester()("agent_spawn.cloud_choice", { schemaVersion: 1, place });
		const { repository, clouds } = result;
		return typeof repository === "string" && Array.isArray(clouds)
			? { repository, clouds: clouds.filter((cloud) => typeof cloud === "string") }
			: undefined;
	} catch {
		return undefined;
	}
}

export interface CloudOffer {
	/** `owner/name` on GitHub. */
	repository: string;
	/** Another cloud has the person's yes for it already. */
	also: boolean;
}

/** Whether to ask the person to let the repository's tasks use the cloud. A
 * backend that can't say is no reason to ask. */
export async function askCloudOffer(body: Record<string, unknown>): Promise<CloudOffer | undefined> {
	try {
		const offer = asRecord((await localRequester()("agent_spawn.cloud_offer", body)).result.offer);
		return typeof offer?.repository === "string" && typeof offer.also === "boolean"
			? { repository: offer.repository, also: offer.also }
			: undefined;
	} catch {
		return undefined;
	}
}

/** Ends a Run whose agent never got a session; false when it has one, or when
 * an older backend can't tell. */
export async function discardStart(operationId: string): Promise<boolean> {
	try {
		const { result } = await localRequester()("agent_spawn.discard", { schemaVersion: 1, operationId });
		const receipt = asRecord(result.receipt);
		return receipt?.operationId === operationId && receipt.state === "failed";
	} catch (cause) {
		if (
			dureBackendCapabilityMissing(cause, "agent_spawn.discard.v1") ||
			dureBackendRefused(cause, "agent_spawn_discard_runtime_present")
		)
			return false;
		throw cause;
	}
}

/** The agent that started this Run hears nothing of how it ends. */
export async function tellNoParent(operationId: string): Promise<void> {
	await localRequester()("agent_spawn.child_result_policy.put", { schemaVersion: 1, operationId, notify: "none" });
}

/** The environments that `login` has published in the cloud, and the one the
 * agent was started with; no `catalog` while the provider can't say. */
export async function readCloudStep(
	provider: Provider,
	login: { referenceId: string; credentialGeneration: string },
	agentId: string,
): Promise<{ catalog?: CloudChoices["catalog"]; environmentId?: string }> {
	const { result, routeAuthority } = await localRequester()("agent_spawn.cloud_environments", {
		schemaVersion: 1,
		providerId: provider,
		...login,
		place: { kind: "no_project" },
	});
	const run = await readAgentRun(agentId, routeAuthority);
	if (!run) return {};
	const { cloudEnvironmentId } = await readRunLaunch(routeAuthority, agentId, run.operationId);
	return { catalog: cloudChoices(provider, result).catalog, environmentId: cloudEnvironmentId };
}

/** Local to this computer. An older backend still supplies recent choices. */
export async function readCloudEnvironments(
	provider: Provider,
	referenceId: string,
	credentialGeneration: string,
	path?: string,
): Promise<CloudChoices> {
	try {
		const request = localRequester();
		const body = {
			schemaVersion: 1,
			providerId: provider,
			referenceId,
			credentialGeneration,
		};
		const place = path ? { kind: "folder", path } : { kind: "no_project" };
		const response = await request("agent_spawn.cloud_environments", {
			...body,
			place,
		}).catch((error) => {
			if (!dureBackendCapabilityMissing(error, CLOUD_ENVIRONMENTS)) throw error;
			return request("agent_spawn.cloud_environments", body);
		});
		return cloudChoices(provider, response.result);
	} catch {
		return { recent: [] };
	}
}
