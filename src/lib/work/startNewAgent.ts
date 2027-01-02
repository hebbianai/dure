import { PROVIDER_CHOICE, prepareWithProviderCheck, providerCheckIncomplete } from "../../../cli/lib/contracts/launch-provider.mjs";
import { acceptLaunchProvider, autoPermission, verifyAutoPlan, verifyProviderPlan } from "./newAgentProvider";
import { validLevelRequest } from "../../../cli/lib/contracts/work-level-launch.mjs";
import { canLaunchProvider, launchPlatform } from "@/lib/agents/providerCatalog";
import { knownBackendLogins } from "@/lib/agents/backendLoginRegistry";
import { UNPICKED_ACCOUNT_CHOICES, accountChoiceCapability } from "../../../cli/lib/contracts/launch-account.mjs";
import { describeLaunchAccount, launchAccountName } from "./launchAccountNotice";
import {
	parseAgentExecutionProfileV1,
	sameAgentExecutionProfileV1,
} from "@/lib/agents/chat/agentConversationContract";
import {
	newAgentFolder,
	separateStartedWorktreePath,
	startWorktree,
} from "./newAgentCheckout";
import { cloudProblem, cloudProvider, cloudWriter, sameCloudPlace, startCloud } from "./cloudPlace";
import { computeTextDigest } from "@/lib/agents/promptIdentity";
import { CloudTaskQuestion, placeStart, privateTask, taskQuestion } from "./startPlace";
import { goOnHere, otherLogin, refusedThere } from "./goOnHere";
import { cloudTaskLimit, unknownPlace } from "./startPlaceNotice";
import { hereKey, PRIVATE_TASK } from "../../../cli/lib/contracts/start-place.mjs";
import { setAgentName } from "@/lib/ipc/dureAgentManager";
import { createAgentStartClient } from "@/lib/ipc/dureAgentStart";
import { folderAnswersHere } from "@/lib/agents/folderAnswersHere";
import { FOLDER_TRUST_DECLINED, waitsForFolderTrust } from "@/lib/ipc/dureFolderQuestions";
import { createPromptAttachmentSave } from "@/lib/agents/promptAttachmentSave";
import { createRegisteredLoginPreparation, resolveAgentRuntimeCredentialPreparation } from "@/lib/agents/agentRuntimeCredentialSwitch";
import { resolveProjectBackend } from "@/lib/agents/projectBackend";
import { readFile, sshReadFile, saveQuickDispatchAttachments } from "@/lib/ipc";
import { bytesToBase64 } from "@/lib/platform/base64";
import { saveSessionFiles } from "@/lib/files/sessionFileTransfer";
import {
	assertDureBackendRouteAuthority,
	DureBackendRequestError,
	dureBackendAuthorityChanged,
	type DureBackendResponse,
	dureBackendCapabilityMissing,
	dureBackendRefused,
} from "@/lib/ipc/dureBackend";
import {
	invalidRunReceipt,
	DureAgentRunError,
	parseReceiptLifecycle,
	stageFailed,
	agentRunTransportError,
} from "@/lib/ipc/dureAgentRun";
import { sameDureBackendRouteAuthority, sameDureBackendRouteTarget } from "@/lib/ipc/dureBackendRoute";
import {
	acceptLaunchAccount,
	readNewAgentAttempt,
	keepNewAgentAttempt,
	forgetNewAgentAttempt,
	type NewAgentAttempt,
} from "./newAgentAttempt";
import {
	isDureDomainIdV1,
	isDureWireTokenV1,
} from "@/lib/ipc/dureProtocolIdentity";
import { asRecord } from "@/lib/payloadGuards";
import { failedStep } from "./failedStart";
import { givingMessage, keptNote, startSettled } from "./startOutcome";
import { sentences, t } from "@/lib/i18n";
import type { PreparedNewAgent, StartedNewAgent, StartNewAgentRequest } from "./newAgentDraft";
export type { StartedNewAgent, StartNewAgentRequest } from "./newAgentDraft";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { useWorkNewStore } from "./workNewStore";
import { useStore } from "@/store";

// Transient controls for the pre-plan wait. Never part of a saved attempt.
interface ProviderCheck {
	signal: AbortSignal;
	checking(active: boolean): void;
}

export type StartNewAgent = (
	request: StartNewAgentRequest,
	check?: ProviderCheck,
	confirmation?: "sendAnyway",
) => Promise<StartedNewAgent>;
export class NewAgentNotStarted extends Error {
	constructor(
		readonly cause: unknown,
		readonly draft?: StartNewAgentRequest,
	) {
		super(cause instanceof Error ? cause.message : String(cause));
	}
}
// An unanswered start retains its exact route, credential and saved files.
const savedFiles = new Map<
	string,
	ReturnType<typeof createPromptAttachmentSave>
>();

export async function prepareNewAgentStart(
	request: StartNewAgentRequest,
): Promise<PreparedNewAgent> {
	if (request.workLevel !== undefined && (!request.autoProvider || !validLevelRequest(request.workLevel))) throw invalidRunReceipt();
	if (request.autoProvider && (request.accountId !== null || request.accountChoice === "fixed" ||
		request.model !== null || (!request.workLevel && request.effort !== null) || request.cloud || request.cloudIfPossible)) throw invalidRunReceipt();
	if (!request.autoProvider && !canLaunchProvider(request.provider, launchPlatform(Boolean(request.hostId || request.cloud))))
		throw new Error(t("work.new.noTurnEndOnWindows"));
	if (request.cloud && !cloudWriter(request.provider))
		throw new Error(t("work.new.backendRequired"));
	const problem = cloudProblem(
		request.provider,
		request.cloud,
		request.files.length,
		Boolean(request.projectId || request.folderPath),
		request.accountId,
	);
	if (problem) throw new Error(problem);
	if (request.cloud && request.hostId) throw invalidRunReceipt();
	const state = useStore.getState();
	const route = await resolveProjectBackend(
		request.hostId
			? { kind: "ssh", sshHostId: request.hostId }
			: { kind: "local" },
	);
	if (!route) throw new Error(t("work.new.backendRequired"));
	if (request.workLevelRoute && !sameDureBackendRouteAuthority(request.workLevelRoute, route))
		throw new DureBackendRequestError("backend_transport_authority_changed",
			t("ipc.dureBackend.generationChanged"), { kind: "authority_changed" });
	const project = state.projects.find(
		(project) => project.id === request.projectId,
	);
	if (request.projectId && !project)
		throw new Error(t("agents.quickDispatch.projectGone"));
	if (request.cloud && project?.sshHostId) throw invalidRunReceipt();
	if (request.manualLogin && (request.autoProvider || request.accountChoice !== "fixed" || request.cloud || request.cloudIfPossible))
		throw invalidRunReceipt();
	const credential = request.manualLogin ? createRegisteredLoginPreparation({
		provider: request.provider, backendProfileId: route.profileId, targetCredentialId: request.accountId,
	}) : request.autoProvider ? undefined : resolveAgentRuntimeCredentialPreparation({
		provider: request.provider,
		backendProfileId: route.profileId,
		routeAuthority: route,
		action: { targetCredentialId: request.accountId },
		agent: undefined,
		accounts: state.accounts,
	});
	const executionProfile = await credential?.({
		routeAuthority: route,
		checkpoint: () => {},
		assertRouteAuthority: async () => {
			await assertDureBackendRouteAuthority(route);
		},
	});
	if (request.manualLogin && (!executionProfile || !sameAgentExecutionProfileV1(request.manualLogin, executionProfile)))
		throw invalidRunReceipt();
	const worktree = await startWorktree(request, newAgentFolder(request, state.projects));
	const files = request.files.map((file) => {
		if (file.dataB64 === undefined)
			throw new Error(t("agents.chat.attachmentUnavailable"));
		return { fileName: file.fileName, dataB64: file.dataB64 };
	});
	const save =
		savedFiles.get(request.requestId) ?? createPromptAttachmentSave();
	savedFiles.set(request.requestId, save);
	const attachments = await save.save(JSON.stringify(route), files, (files) =>
		request.hostId
			? saveSessionFiles(request.hostId, files)
			: saveQuickDispatchAttachments(request.requestId, files),
	);
	return {
		route,
		body: {
			schemaVersion: 1,
			idempotencyKey: request.requestId,
			note: request.body,
			attachments,
			place: request.folderPath
				? { kind: "folder", path: request.folderPath }
				: project
					? { kind: "folder", path: project.path }
					: { kind: "no_project" },
			...(worktree ? { worktree } : {}),
			...(request.name?.trim() ? { name: request.name.trim() } : {}),
			providerId: request.autoProvider ? "auto" : request.provider,
			...(request.workLevel ? { workLevel: request.workLevel } : {}),
			...(request.interactionPreference ? { interactionPreference: request.interactionPreference } : {}),
			...(executionProfile ? { executionProfile } : {}),
			...(request.model ? { model: request.model } : {}),
			...(request.effort ? { effort: request.effort } : {}),
			...(request.autoProvider
				? { permissionOverride: autoPermission(request.permission) }
				: request.permission === "inherit" ? {}
				: { permissionOverride: request.permission }),
			...(request.reportsTo
				? { parentClaim: { agentId: request.reportsTo } }
				: {}),
		},
	};
}

/** The same backend operation as dure run. Its transport gates the capability;
 * no client fallback may create another agent after an uncertain response. */
async function statusOf(attempt: NewAgentAttempt) {
	const client = createAgentStartClient();
	const read = async (route: PreparedNewAgent["route"]) => {
		const status = await client.status(attempt.request.requestId, route);
		if ((attempt.request.autoProvider || attempt.request.manualLogin) &&
			!sameDureBackendRouteAuthority(status.routeAuthority, route)) throw invalidRunReceipt();
		return status;
	};
	try {
		return await read(attempt.prepared.route);
	} catch (cause) {
		if (!dureBackendAuthorityChanged(cause)) throw cause;
		const previous = attempt.prepared.route;
		const route = await resolveProjectBackend(
			attempt.request.hostId
				? { kind: "ssh", sshHostId: attempt.request.hostId }
				: { kind: "local" },
		);
		if (
			!route ||
			route.profileId !== previous.profileId ||
			route.backend.id !== previous.backend.id ||
			!sameDureBackendRouteTarget(route.target, previous.target)
		)
			throw cause;
		if (attempt.request.autoProvider || attempt.request.manualLogin) {
			const status = await read(route);
			// Only a preparation was sent. Recover its files or ask for
			// its recorded plan on this verified route on explicit retry.
			if (awaitingProvider(attempt))
				attempt.prepared = { ...attempt.prepared, route };
			return status;
		}
		attempt.prepared = { ...attempt.prepared, route };
		await keepNewAgentAttempt(attempt);
		return client.status(attempt.request.requestId, route);
	}
}

function missingReceipt(call: DureBackendResponse): boolean {
	if (call.result.schemaVersion !== 1 || !("receipt" in call.result))
		throw invalidRunReceipt();
	return call.result.receipt === null;
}

/** Whoever removed the agent, or didn't trust its folder, ended its Run, so
 * this key starts nothing more. */
function removedRun(call: DureBackendResponse): boolean {
	return asRecord(call.result.receipt)?.state === "failed";
}

function whyEnded(call: DureBackendResponse): string {
	return asRecord(call.result.receipt)?.terminalCode === FOLDER_TRUST_DECLINED
		? t("agents.startFailure.folderNotTrusted")
		: t("work.new.notStarted");
}

async function unlock(
	attempt: NewAgentAttempt,
	cause: unknown,
): Promise<never> {
	const { request, prepared } = attempt;
	if (request.files.some((file) => file.dataB64 === undefined))
		await assertDureBackendRouteAuthority(prepared.route);
	const files = await Promise.all(
		request.files.map(async (file, index) => {
			if (file.dataB64 !== undefined) return file;
			const path = prepared.body.attachments?.[index];
			if (!path) throw new Error(t("agents.chat.attachmentUnavailable"));
			const saved = request.hostId
				? await sshReadFile({ id: request.hostId, path })
				: await readFile(path);
			if (saved.truncated || saved.size !== file.bytes)
				throw new Error(t("agents.chat.attachmentUnavailable"));
			const dataB64 =
				saved.kind === "text" || saved.kind === "markdown"
					? bytesToBase64(new TextEncoder().encode(saved.content))
					: saved.content;
			return { ...file, dataB64 };
		}),
	);
	await forgetNewAgentAttempt(request.requestId);
	savedFiles.delete(request.requestId);
	if (cause instanceof CloudTaskQuestion) throw new NewAgentNotStarted(cause);
	throw new NewAgentNotStarted(cause, { ...request, files });
}

export const startNewAgent: StartNewAgent = async (asked, check, confirmation) => {
	let attempt = readNewAgentAttempt();
	let successor: PreparedNewAgent["route"] | undefined;
	// The cloud refused this start, and it went on here under its second key.
	const request = attempt?.request.requestId === hereKey(asked.requestId)
		? { ...asked, requestId: attempt.request.requestId }
		: asked;
	if (asked.startOn !== undefined && (!attempt || asked.requestId !== attempt.request.requestId ||
		asked.autoProvider || asked.manualLogin || attempt.request.autoProvider || attempt.request.manualLogin))
		throw new Error(t("work.new.startPending"));
	if (attempt && attempt.request.requestId !== request.requestId)
		throw new Error(t("work.new.startPending"));
	if (attempt) {
		if (attempt.request.body !== request.body) throw invalidRunReceipt();
		const status = await statusOf(attempt).catch((cause: unknown) => {
			throw agentRunTransportError(cause);
		});
		if (request.startOn) {
			const here = await goOnHere(attempt, status, prepareNewAgentStart, request.startOn);
			if (!here) throw invalidRunReceipt();
			return sendOnHere(here, attempt, status);
		}
		const missing = missingReceipt(status);
		if (attempt.request.autoProvider || attempt.request.manualLogin) {
			verifyProviderStatus(attempt, status, missing);
			if (!request.checkOnly && !awaitingProvider(attempt) &&
				!sameDureBackendRouteAuthority(status.routeAuthority, attempt.prepared.route))
				successor = status.routeAuthority;
		}
		if (missing) {
			// The resolved provider is always saved before apply. A lost
			// preparation alone cannot have delivered the draft.
			if (!attempt.uncertain || awaitingProvider(attempt))
				return unlock(attempt, new Error(t("work.new.notStarted")));
			if (request.checkOnly) throw new Error(t("work.new.startPending"));
		} else if (removedRun(status) && (request.checkOnly || attempt.prepared.chosenPlace?.kind !== "cloud")) {
			return unlock(attempt, new Error(whyEnded(status)));
		} else {
			if (!attempt.uncertain) {
				attempt.uncertain = true;
				await keepNewAgentAttempt(attempt);
			}
			if (
				request.checkOnly ||
				asRecord(status.result.receipt)?.state === "succeeded" ||
				asRecord(status.result.receipt)?.state === "prompt_delivery_uncertain"
			) {
				const refused = await refusedThere(attempt, status).catch(() => undefined);
				const unknown = attempt.prepared.chosenPlace?.kind === "cloud" && !refused;
				return completeStart(request, attempt.prepared, status, unknown, otherLogin(attempt, refused));
			}
			const here = await goOnHere(attempt, status, prepareNewAgentStart).catch((cause: unknown) => {
				throw agentRunTransportError(cause);
			});
			if (here) return sendOnHere(here, attempt, status);
			const recovery = asRecord(asRecord(status.result.receipt)?.recovery);
			if (attempt.afterRefusal && attempt.prepared.chosenPlace?.kind === "cloud" &&
				(recovery?.stage ?? asRecord(recovery?.inputs)?.stage) === "structured_prompt_delivery" &&
				recovery?.kind !== "continue")
				return completeStart(request, attempt.prepared, status, true);
			if (removedRun(status)) return unlock(attempt, new Error(whyEnded(status)));
		}
	} else {
		if (request.checkOnly)
			throw new NewAgentNotStarted(new Error(t("work.new.notStarted")));
		try {
			const prepared = await placeStart(request, await prepareNewAgentStart(request), confirmation === "sendAnyway");
			const { chosenPlace } = prepared;
			attempt = {
				schemaVersion: 1,
				// New hadn't read the repository's choice yet. An older app reads a
				// chosen place only beside `cloudIfPossible`.
				request: chosenPlace && !request.cloudIfPossible
					? { ...request, cloudIfPossible: true, cloudSetFor: (chosenPlace.kind === "cloud" && chosenPlace.setFor) || "" }
					: request,
				prepared,
				uncertain: false,
			};
		} catch (cause) {
			throw new NewAgentNotStarted(taskQuestion(request, cause) ?? cause);
		}
	}
	return sendKept(request, attempt, check, successor);
};

/** statusOf has verified the current route. A replay keeps the plan's
 * creator generation. A missing plan can be created on the new generation. */
function verifyProviderStatus({ request, prepared }: NewAgentAttempt, status: DureBackendResponse, missing: boolean) {
	const receipt = asRecord(status.result.receipt);
	const recovery = asRecord(receipt?.recovery);
	const lifecycle = recovery && parseReceiptLifecycle(receipt?.state, recovery, receipt?.terminalCode);
	if (missing) return;
	const plan = asRecord(receipt?.plan);
	if (!lifecycle || receipt?.schemaVersion !== 1 || !plan ||
		lifecycle.state === "manual_intervention_required") throw invalidRunReceipt();
	if (request.autoProvider) verifyAutoPlan(prepared, plan);
	else {
		const { login } = verifyProviderPlan(prepared, plan);
		if (!request.manualLogin || !sameAgentExecutionProfileV1(login, request.manualLogin)) throw invalidRunReceipt();
	}
}

function awaitingProvider({ request, prepared }: NewAgentAttempt) {
	return request.autoProvider && prepared.body.providerId === "auto" && !prepared.providerNotice;
}

async function sendKept(
	request: StartNewAgentRequest, attempt: NewAgentAttempt, check?: ProviderCheck,
	successor?: PreparedNewAgent["route"],
): Promise<StartedNewAgent> {
	// A stored attempt can still read an earlier answer on this build.
	const cloud = startCloud(attempt.request, attempt.prepared.chosenPlace);
	if (cloud && !cloudWriter(attempt.request.provider))
		throw new NewAgentNotStarted(new Error(t("work.new.backendRequired")));
	// Never renew a stored confirmation from a draft on replay.
	const { confirmedPromptDigest, note } = attempt.prepared.body;
	if (attempt.uncertain && confirmedPromptDigest !== undefined && (!cloud || confirmedPromptDigest !== await computeTextDigest(note)))
		throw invalidRunReceipt();
	const previousUncertainty = attempt.uncertain && !awaitingProvider(attempt);
	attempt.uncertain = true;
	try {
		await keepNewAgentAttempt(attempt);
	} catch (cause) {
		if (!previousUncertainty) throw new NewAgentNotStarted(cause);
		throw cause;
	}
	const retained = attempt;
	const call = await (successor
		? createAgentStartClient().start(attempt.prepared.body, successor)
		: sendStart(attempt, previousUncertainty ? undefined : check))
		.catch(async (cause: unknown) => {
			if (cause instanceof NewAgentNotStarted) throw cause;
			if (
				!previousUncertainty &&
				(dureBackendCapabilityMissing(cause, "agent_spawn.start.v1") ||
					dureBackendCapabilityMissing(cause, PROVIDER_CHOICE) ||
					dureBackendCapabilityMissing(cause, PRIVATE_TASK) ||
					dureBackendCapabilityMissing(cause, "agent_spawn.cloud.v1") ||
					dureBackendCapabilityMissing(cause, "agent_spawn.cloud_claude.v1") ||
					dureBackendCapabilityMissing(cause, "agent_spawn.cloud_antigravity.v1") ||
					dureBackendRefused(cause, "backend_transport_operation_not_listed"))
			) {
				return unlock(retained, new Error(t("work.new.backendRequired")));
			}
			if (
				!previousUncertainty &&
				cause instanceof DureBackendRequestError &&
				cause.failure.kind === "operation" &&
				cause.failure.disposition === "terminal"
			) {
				retained.uncertain = false;
				await keepNewAgentAttempt(retained);
				const status = await statusOf(retained);
				if (missingReceipt(status)) {
					const question = taskQuestion(retained.request, cause);
					if (question) return unlock(retained, question);
					const seen = privateTask(retained.request, cause);
					const message = seen ? sentences([seen, t("work.new.notStarted")]) : cloud && (cause.code === "cloud_task_limit"
						? cloudTaskLimit(cause.details?.alternative, useStore.getState().accounts)
						: cloudProvider(request.provider)?.failure(cause.code));
					return unlock(
						retained,
						message ? new Error(message) : agentRunTransportError(cause),
					);
				}
				retained.uncertain = true;
				await keepNewAgentAttempt(retained);
				return status;
			}
			const seen = privateTask(retained.request, cause);
			if (seen) throw new Error(sentences([seen, t("work.place.unknown", {
				cloud: cloudProvider(retained.request.provider)?.name ?? retained.request.provider,
			})]));
			throw agentRunTransportError(cause);
		});
	if ((attempt.request.autoProvider || attempt.request.manualLogin) &&
		!sameDureBackendRouteAuthority(call.routeAuthority, successor ?? attempt.prepared.route)) throw invalidRunReceipt();
	const settled = await folderAnswered(attempt, call);
	// Without an answer Dure doesn't know that the cloud refused it.
	const here = await goOnHere(attempt, settled, prepareNewAgentStart).catch(() => undefined);
	if (here) return sendOnHere(here, attempt, settled);
	if (removedRun(settled)) return unlock(attempt, new Error(whyEnded(settled)));
	return completeStart(request, attempt.prepared, settled, attempt.prepared.chosenPlace?.kind === "cloud");
}

function sendOnHere(
	here: NonNullable<Awaited<ReturnType<typeof goOnHere>>>,
	attempt: NewAgentAttempt,
	answer: DureBackendResponse,
): Promise<StartedNewAgent> {
	if ("proven" in here) return completeStart(attempt.request, attempt.prepared, answer, false, here.alternative);
	if ("released" in here)
		return completeStart(attempt.request, attempt.prepared, answer, false, undefined, here.released)
			.catch((cause: unknown) => unlock(attempt, cause));
	if ("said" in here) throw new Error(here.said);
	return sendKept(here.next.request, here.next);
}

/** How often New looks whether its start's folder question is answered. */
const FOLDER_ANSWER_POLL_MS = 1_500;
/** How long an answered start may take, as the backend's own limit for one. */
const FOLDER_ANSWER_START_MS = 180_000;

/** The start once the person has answered whether to trust its folder. This
 * computer's main window asks; the backend then starts the agent or ends the
 * start. An older server's question is answered there, so New says so. */
async function folderAnswered(
	attempt: NewAgentAttempt,
	call: DureBackendResponse,
): Promise<DureBackendResponse> {
	let latest = call;
	const { profileId } = attempt.prepared.route;
	if (
		(attempt.request.hostId && !folderAnswersHere(profileId)) ||
		!waitsForFolderTrust(asRecord(latest.result.receipt))
	)
		return latest;
	let started = 0;
	const tellWaits = (folderWaits: boolean) => {
		if (useWorkNewStore.getState().folderWaits !== folderWaits) useWorkNewStore.setState({ folderWaits });
	};
	try {
		for (;;) {
			const receipt = asRecord(latest.result.receipt);
			const waits = waitsForFolderTrust(receipt);
			tellWaits(waits);
			if (waits) started = 0;
			// Answered: the agent is starting, until the start says how it went.
			else if (receipt?.state === "applying" || receipt?.state === "inspect_before_retry" || givingMessage(receipt)) {
				started ||= Date.now();
				if (Date.now() - started >= FOLDER_ANSWER_START_MS) return latest;
			} else return latest;
			await new Promise((resolve) => setTimeout(resolve, FOLDER_ANSWER_POLL_MS));
			latest = await statusOf(attempt).catch((cause: unknown) => {
				throw agentRunTransportError(cause);
			});
		}
	} finally {
		tellWaits(false);
	}
}

/** One preview for both a person's typed name and the account decision.
 * Only a missing capability proves that the backend never saw the preview. */
async function sendStart(attempt: NewAgentAttempt, check?: ProviderCheck): Promise<DureBackendResponse> {
	const { prepared, request } = attempt;
	const { body, route } = prepared;
	const client = createAgentStartClient();
	const profile = body.executionProfile;
	// The login of a place that Dure chose was checked together with it.
	const choice = !request.autoProvider && prepared.chosenPlace?.kind !== "cloud" && !prepared.accountNotice && profile &&
		(profile.kind === "provider_default" || profile.credential_generation)
		? request.accountChoice ?? (!request.cloud && profile.kind === "credential_reference" ? "fixed" : undefined)
		: undefined;
	let preview: DureBackendResponse | undefined;
	if (awaitingProvider(attempt)) {
		const refusalCode = (error: unknown) =>
			error instanceof DureBackendRequestError && error.failure.kind === "operation" ? error.code : undefined;
		const signal = check?.signal;
		check?.checking(true);
		try {
			preview = await prepareWithProviderCheck(
				{ ...body, prepareOnly: true },
				(question) => client.start(question, route),
				{ signal, refusalCode },
			);
			// A different choice can supersede preparation, never an apply.
			signal?.throwIfAborted();
		} catch (error) {
			if (providerCheckIncomplete(refusalCode(error)) || (signal?.aborted && error === signal.reason)) {
				return unlock(attempt, signal?.aborted ? signal.reason : error);
			}
			throw error;
		} finally {
			check?.checking(false);
		}
		attempt.prepared = acceptLaunchProvider(prepared, preview.result);
		await keepNewAgentAttempt(attempt);
	} else if (choice) {
		for (const wanted of choice === "app_selected" ? UNPICKED_ACCOUNT_CHOICES : [choice]) {
			try {
				preview = await client.start({ ...body, prepareOnly: true, accountChoice: wanted }, route);
				break;
			} catch (cause) {
				if (!dureBackendCapabilityMissing(cause, accountChoiceCapability(profile, request.cloud, wanted))) throw cause;
			}
		}
		if (preview) {
			if (request.manualLogin) verifyProviderPlan(prepared, asRecord(asRecord(preview.result.receipt)?.plan));
			attempt.prepared = acceptLaunchAccount(prepared, preview.result, choice, request.cloud);
			if (attempt.prepared.accountNotice) await keepNewAgentAttempt(attempt);
		}
	}
	if (body.name && body.parentClaim) {
		// Name attribution is optional. A refused name-only preview is
		// reported by the start itself.
		try {
			preview ??= await client.start({ ...body, prepareOnly: true }, route);
			const agentId = asRecord(asRecord(preview.result.receipt)?.plan)?.agentId;
			if (typeof agentId === "string")
				await setAgentName(route.profileId, { agentId, name: body.name, initial: true });
		} catch {
			// An older backend may not record who named the agent.
		}
	}
	return client.start(attempt.prepared.body, route);
}

/** Why a backend opens no conversation with an agent it no longer has. */
const AGENT_REMOVED: ReadonlySet<string> = new Set([
	"hosting.agent_unknown",
	"hosting.server_agent_unknown",
]);

/** The folder a start works in. The backend names none once its project was
 * taken out of Dure: it is then the folder that New asked for. */
function placeOf(
	answered: unknown,
	asked: PreparedNewAgent["body"]["place"],
): string | undefined {
	if (answered === null) return asked.kind === "folder" ? asked.path : undefined;
	const place = asRecord(answered);
	return typeof place?.path === "string" &&
		(place.kind === "project" || place.kind === "no_project")
		? place.path
		: undefined;
}

function startedWorktreePath(
	receipt: Record<string, unknown> | undefined,
	planned: Record<string, unknown> | undefined,
	place: string,
	cloud: boolean,
): string | undefined {
	if (cloud) return undefined;
	const worktree = asRecord(planned?.worktree);
	if (worktree?.kind === "project_root" || worktree?.kind === "cloud") {
		return undefined;
	}
	const registration = asRecord(receipt?.checkoutRegistration);
	const regInstance = asRecord(registration?.instance);
	const worktreeInstance = asRecord(worktree?.instance);
	const candidate =
		(typeof regInstance?.canonicalPath === "string" && regInstance.canonicalPath) ||
		(typeof worktree?.checkoutPath === "string" && worktree.checkoutPath) ||
		(typeof worktreeInstance?.canonicalPath === "string" &&
			worktreeInstance.canonicalPath) ||
		undefined;
	return separateStartedWorktreePath({ place, worktreePath: candidate, cloud });
}

async function completeStart(
	request: StartNewAgentRequest,
	start: PreparedNewAgent,
	call: DureBackendResponse,
	/** Whether Dure chose the cloud and can't tell if it took the task. */
	unknown = false,
	alternative?: string,
	/** What follows the refusal's own sentence. */
	noted?: string,
): Promise<StartedNewAgent> {
	const cloud = startCloud(request, start.chosenPlace);
	const receipt = asRecord(call.result.receipt);
	const plan = asRecord(receipt?.plan);
	const planned = asRecord(plan?.request);
	const login = parseAgentExecutionProfileV1(planned?.executionProfile);
	const automatic = request.autoProvider ? verifyAutoPlan(start, plan) : undefined;
	if (request.manualLogin) verifyProviderPlan(start, plan);
	const note = keptNote(call.result);
	const place = placeOf(call.result.place, start.body.place);
	const recovery = asRecord(receipt?.recovery);
	const lifecycle =
		recovery &&
		parseReceiptLifecycle(receipt?.state, recovery, receipt?.terminalCode);
	const authority = asRecord(plan?.authority);
	if (
		call.result.schemaVersion !== 1 ||
		receipt?.schemaVersion !== 1 ||
		!lifecycle ||
		authority?.backendId !== call.backend.id ||
		!isDureWireTokenV1(authority?.backendGeneration) ||
		(planned?.idempotencyKey !== undefined &&
			planned.idempotencyKey !== request.requestId) ||
		!sameCloudPlace(planned?.worktree, cloud) ||
		(!automatic && (request.accountChoice || cloud || start.body.executionProfile?.kind === "credential_reference") &&
			(planned?.providerId !== request.provider ||
				!login ||
				!start.body.executionProfile ||
				!sameAgentExecutionProfileV1(login, start.body.executionProfile))) ||
		(cloud && asRecord(plan?.launch)?.interactionProfile !== "structured_protocol") ||
		!isDureDomainIdV1(plan?.agentId) ||
		typeof planned?.agentName !== "string" ||
		!planned.agentName.trim()
	) {
		throw invalidRunReceipt();
	}
	if (!startSettled(call.result)) {
		const details = {
			idempotencyKey: request.requestId,
			operationId: receipt.operationId,
			state: lifecycle.state,
			recovery: lifecycle.recovery,
		};
		if (lifecycle.state === "retry_required") {
			const step = failedStep(lifecycle.recovery, planned);
			const sentence = unknown && step.stage === "structured_prompt_delivery"
				? unknownPlace(request.provider, step.errorCode)
				: noted && [step.sentence, noted].filter(Boolean).join(" ");
			throw stageFailed(sentence ? { ...step, sentence } : step, { ...details, alternative });
		}
		throw new DureAgentRunError(
			lifecycle.recovery.errorCode ??
				lifecycle.terminalCode ??
				"agent_run_start_pending",
			lifecycle.state === "prompt_delivery_uncertain"
				? t("work.new.promptUncertain")
				: lifecycle.terminalCode
					? t("agents.startFailure.general")
					: t("work.new.startPending"),
			details,
		);
	}
	if (!note || place === undefined) throw invalidRunReceipt();
	const opened = await directConversations().openWith(
		start.route.profileId,
		plan.agentId,
	);
	// An agent removed since leaves its conversation, with the message in it.
	if (
		"refused" in opened
			? !AGENT_REMOVED.has(opened.refused.reason)
			: opened.conversation !== note.conversation
	)
		throw new Error(t("work.conversation.reading"));
	// The main window joins this receipt and the conversation feed. Never
	// hold a successful start open for a second read of the running agent.
	await forgetNewAgentAttempt(request.requestId);
	savedFiles.delete(request.requestId);
	const worktreePath = startedWorktreePath(
		receipt,
		planned,
		place,
		Boolean(cloud),
	);
	const accounts = request.hostId ? [] : useStore.getState().accounts;
	const registry = knownBackendLogins(start.route.profileId, request.provider);
	const nameOf = (id: string) => launchAccountName(id, request.provider, accounts, registry) ?? id;
	const chosen = start.chosenPlace;
	return {
		requestId: request.requestId,
		agentId: plan.agentId,
		...(automatic && start.providerNotice
			? { providerNotice: { provider: automatic.provider, notice: start.providerNotice } } : {}),
		...(start.accountNotice && login
			? { accountNotice: describeLaunchAccount(
				start.accountNotice, request.accountId, login.kind === "credential_reference" ? login.reference_id : null,
				request.provider, accounts, registry, cloud,
			) } : {}),
		...(chosen
			? { placeNotice: {
				place: chosen, provider: request.provider,
				...(login?.kind === "credential_reference" ? { account: nameOf(login.reference_id) } : {}),
				...(chosen.kind === "here" && chosen.why.id !== undefined ? { elsewhere: nameOf(chosen.why.id) } : {}),
			} }
			: {}),
		...(start.cloudOffer ? { cloudOffer: { provider: request.provider, body: start.cloudOffer } } : {}),
		name: planned.agentName,
		profile: start.route.profileId,
		conversation: note.conversation,
		seq: note.seq,
		place: cloud
			? cloudProvider(request.provider)?.name ?? request.provider
			: place,
		...(cloud ? { cloud: true as const } : {}),
		...(worktreePath ? { worktreePath } : {}),
	};
}

/** A read on the chosen backend; naming has no client rule or launch side effect. */
export async function suggestNewAgentName(
	note: string,
	hostId: string | null,
): Promise<string> {
	const route = await resolveProjectBackend(
		hostId ? { kind: "ssh", sshHostId: hostId } : { kind: "local" },
	);
	if (!route) throw new Error(t("work.new.backendRequired"));
	return createAgentStartClient().suggestName(note, route);
}
