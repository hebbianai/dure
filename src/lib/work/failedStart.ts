// A Run that never got its agent running (#3532): what its record on the
// backend says, and its two ways out. Trying again goes on with the same Run;
// removing ends it, and its worktree and branch stay.
import { parseAgentExecutionProfileV1 } from "@/lib/agents/chat/agentConversationContract";
import { PROVIDER_IDS } from "@/lib/agents/providerCatalog";
import { FOLDER_WAITING, START_LOGIN_CODES, type StartStepFailure } from "@/lib/agents/startStepWords";
import { t } from "@/lib/i18n";
import { createRunRequester, invalidRunReceipt, parseReceiptLifecycle } from "@/lib/ipc/dureAgentRun";
import { dureBackendCapabilityMissing, dureBackendRefused } from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { FOLDER_TRUST_DECLINED } from "@/lib/ipc/dureFolderQuestions";
import { isDureDomainIdV1 } from "@/lib/ipc/dureProtocolIdentity";
import { asRecord, nonEmptyString } from "@/lib/payloadGuards";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import type { PrincipalId, TeamMessage } from "@/lib/team/teamModel";
import { cloudProvider } from "@/lib/work/cloudPlace";
import type { Provider } from "@/types";

export interface FailedStart {
	/** A manager link named this child before it had a Work conversation. */
	readonly unlisted?: { readonly profile: string; readonly sinceMs: number; readonly lead?: string };
	readonly agentId: string;
	readonly name: string;
	readonly operationId: string;
	/** Nothing can go on with it: its Run was ended, or its first words are kept
	 * nowhere. */
	readonly onlyRemove?: true;
	/** The person didn't trust its folder, which ended its Run (#3460). */
	readonly folderDeclined?: true;
	/** The step that failed. A start that was cut off names none. */
	readonly step?: StartStepFailure;
	/** Only a login named by the original Run. An absent profile is unknown. */
	readonly login?: { readonly provider: Provider; readonly referenceId?: string };
	readonly authority: DureBackendRouteAuthorityV1;
	readonly planToken: string;
	readonly lastSequence: number;
	/** Where its first message is kept; absent when it has none. */
	readonly note?: { readonly conversation: string; readonly seq: number };
}

/** `starting`: it may still be at it. `waits`: for the person's answer about its
 * folder (#3460). `other`: it has, had or will have no agent that this could
 * say anything of. */
type StartReading =
	| { readonly is: "failed"; readonly start: FailedStart; readonly updatedAtMs: number }
	| { readonly is: "waits"; readonly name: string; readonly updatedAtMs: number }
	| { readonly is: "starting" }
	| { readonly is: "other" };

/** A start that recorded nothing for this long was cut off. Its first use of
 * a provider can download that provider's program, which takes minutes. */
export const CUT_OFF_MS = 10 * 60_000;

/** How a Run ends that was removed, or whose folder the person didn't trust.
 * Removing it again finishes what an interrupted removal left. */
const ENDED: ReadonlySet<unknown> = new Set(["agent_spawn_discarded", FOLDER_TRUST_DECLINED]);

/** The steps before the agent's runtime is recorded. A later one failed with
 * the agent running. */
const BEFORE_RUNTIME: ReadonlySet<string> = new Set(["worktree", "runtime_launch", "structured_launch"]);

/** The step a start stopped at, from its Run's record. */
export function failedStep(
	{ stage, errorCode, detail }: { stage: string; errorCode: string; detail?: string | null },
	planned: Record<string, unknown>,
): StartStepFailure {
	const worktree = asRecord(planned.worktree);
	const providerId = typeof planned.providerId === "string" ? planned.providerId : undefined;
	const cloud = worktree?.kind === "cloud";
	const sentence = cloud && providerId ? cloudProvider(providerId as Provider)?.failure(errorCode) : undefined;
	return {
		stage,
		errorCode,
		...(detail ? { detail } : {}),
		...(providerId ? { providerId } : {}),
		...(worktree?.kind === "dedicated" && typeof worktree.branch === "string" ? { branch: worktree.branch } : {}),
		...(cloud ? { cloud } : {}),
		// The Run holds its request, and its account with it.
		sameAccount: true,
		...(sentence ? { sentence } : {}),
	};
}

const position = (value: unknown): value is number => Number.isSafeInteger(value) && Number(value) >= 1;

/** Where a start's first message is kept, by a start or status answer. The
 * backend writes it there before it launches the agent, and looks it up again
 * for each status: none means that no conversation holds the message. */
export function keptNote(result: Record<string, unknown>): FailedStart["note"] {
	const kept = asRecord(result.conversation);
	return nonEmptyString(kept?.conversation) && position(kept?.seq)
		? { conversation: kept.conversation, seq: kept.seq }
		: undefined;
}

function readingOf(
	agentId: string,
	result: Record<string, unknown>,
	authority: DureBackendRouteAuthorityV1,
	nowMs: number,
): StartReading {
	const receipt = asRecord(result.receipt);
	const plan = asRecord(receipt?.plan);
	const request = asRecord(plan?.request);
	const recovery = asRecord(receipt?.recovery);
	const lifecycle = recovery && parseReceiptLifecycle(receipt?.state, recovery, receipt?.terminalCode);
	if (
		result.schemaVersion !== 1 ||
		!lifecycle ||
		plan?.agentId !== agentId ||
		!isDureDomainIdV1(receipt?.operationId) ||
		typeof plan.planToken !== "string" ||
		!position(receipt.lastSequence) ||
		typeof receipt.updatedAtMs !== "number" || !Number.isSafeInteger(receipt.updatedAtMs) || receipt.updatedAtMs < 0 ||
		typeof request?.agentName !== "string"
	)
		throw invalidRunReceipt();
	const { updatedAtMs } = receipt;
	let step: StartStepFailure | undefined;
	if (lifecycle.state === "retry_required") {
		if (!BEFORE_RUNTIME.has(lifecycle.recovery.stage)) return { is: "other" };
		if (lifecycle.recovery.errorCode === FOLDER_WAITING) return { is: "waits", name: request.agentName, updatedAtMs };
		step = failedStep(lifecycle.recovery, request);
	} else if (lifecycle.state === "applying" || lifecycle.state === "inspect_before_retry") {
		if (nowMs - updatedAtMs < CUT_OFF_MS) return { is: "starting" };
		const completed = Array.isArray(receipt.completed) ? receipt.completed : [];
		// Past its launch, its agent has a runtime.
		if (completed.some((each) => /^(runtime|structured)_launch$/.test(String(asRecord(each)?.stage)))) return { is: "other" };
	} else if (lifecycle.state !== "failed" || !ENDED.has(lifecycle.terminalCode)) return { is: "other" };
	const note = keptNote(result);
	const wordsLost = typeof request.promptDigest === "string" && !note;
	const provider = step && !step.cloud && START_LOGIN_CODES.has(step.errorCode)
		? PROVIDER_IDS.find((id) => id === step.providerId)
		: undefined;
	const login = provider && parseAgentExecutionProfileV1(request.executionProfile);
	const declined = lifecycle.state === "failed" && lifecycle.terminalCode === FOLDER_TRUST_DECLINED;
	return {
		is: "failed",
		updatedAtMs,
		start: {
			agentId,
			name: request.agentName,
			operationId: receipt.operationId,
			...(lifecycle.state === "failed" || wordsLost ? { onlyRemove: true } : {}),
			...(declined ? { folderDeclined: true } : {}),
			...(step ? { step } : {}),
			...(provider && login ? {
				login: { provider, ...(login.kind === "credential_reference" ? { referenceId: login.reference_id } : {}) },
			} : {}),
			authority,
			planToken: plan.planToken,
			lastSequence: receipt.lastSequence,
			...(note ? { note } : {}),
		},
	};
}

/** What the record of `agentId`'s Run on the backend `profile` says of its
 * start. */
export async function readStart(
	profile: string,
	agentId: string,
	{ request = createRunRequester(undefined, profile), nowMs = Date.now() } = {},
): Promise<StartReading> {
	const listed = await request("agent_spawn.list", { schemaVersion: 1, selector: agentId }, { kind: "complete_selected_snapshot" });
	const run = (Array.isArray(listed.result.runs) ? listed.result.runs : [])
		.map(asRecord)
		.find((each) => each?.agentId === agentId);
	if (!run) return { is: "other" };
	const { result, routeAuthority } = await request(
		"agent_spawn.status",
		{ schemaVersion: 1, operationId: run.operationId, includeStart: true },
		{ kind: "exact", authority: listed.routeAuthority },
	);
	return readingOf(agentId, result, routeAuthority, nowMs);
}

/** Check the exact Run before opening an account on a possibly reconfigured server. */
export async function confirmStartLogin(start: FailedStart, request = createRunRequester()) {
	const { result, routeAuthority } = await request(
		"agent_spawn.status",
		{ schemaVersion: 1, operationId: start.operationId, includeStart: true },
		{ kind: "exact", authority: start.authority },
	);
	const current = readingOf(start.agentId, result, routeAuthority, Date.now());
	if (current.is !== "failed" || current.start.operationId !== start.operationId ||
		current.start.planToken !== start.planToken || !current.start.login ||
		current.start.login.provider !== start.login?.provider ||
		current.start.login.referenceId !== start.login.referenceId) throw invalidRunReceipt();
}

/** Its first message, as the backend started it with. A start with files was
 * given their paths, which the conversation doesn't keep. */
async function firstNote(profile: string, note: NonNullable<FailedStart["note"]>): Promise<string> {
	const there = directConversations().workspaceOf(profile);
	const page = await there?.client.query(there.organization, {
		read: "messages",
		conversation: note.conversation,
		range: { after: note.seq - 1 },
		limit: 1,
	});
	const message =
		page && "answer" in page && page.answer === "messages"
			? page.messages.find(({ seq }) => seq === note.seq)
			: undefined;
	if (!message?.body || message.editedAtMs !== undefined) throw new Error(t("work.failedStart.noteUnread"));
	if (message.attachments?.length) throw new Error(t("work.failedStart.noteHasFiles"));
	return message.body;
}

/** The messages of a conversation whose agent never started: the person's went
 * to no one. They wait for another try, while there can be one. */
export function undelivered(
	messages: readonly TeamMessage[],
	viewer: PrincipalId | undefined,
	start: Pick<FailedStart, "onlyRemove">,
): TeamMessage[] {
	const receipt = start.onlyRemove ? "none" : "waits";
	return messages.map((message) => (message.author === viewer ? { ...message, receipt } : message));
}

/** Goes on with the same Run. A step that fails again is a new reading, not
 * an error. */
export async function retryStart(
	profile: string,
	start: FailedStart,
	{ request = createRunRequester(), readNote = firstNote } = {},
): Promise<void> {
	const prompt = start.note && (await readNote(profile, start.note));
	await request(
		"agent_spawn.apply",
		{
			schemaVersion: 1,
			operationId: start.operationId,
			planToken: start.planToken,
			expectedLastSequence: start.lastSequence,
			...(prompt === undefined ? {} : { prompt }),
		},
		{ kind: "exact", authority: start.authority },
	);
}

/** Ends the Run for good. Asking again is safe. */
export async function removeStart(start: FailedStart, { request = createRunRequester() } = {}): Promise<void> {
	const { result } = await request(
		"agent_spawn.discard",
		{ schemaVersion: 1, operationId: start.operationId },
		{ kind: "exact", authority: start.authority },
	).catch((cause: unknown) => {
		if (dureBackendCapabilityMissing(cause, "agent_spawn.discard.v1")) throw new Error(t("work.failedStart.updateBackend"));
		if (dureBackendRefused(cause, "agent_spawn_discard_runtime_present")) throw new Error(t("work.failedStart.hasSession"));
		if (dureBackendRefused(cause, "agent_spawn_discard_runtime_unreadable")) throw new Error(t("work.failedStart.unreadable"));
		throw cause;
	});
	const receipt = asRecord(result.receipt);
	if (receipt?.operationId !== start.operationId || receipt.state !== "failed") throw invalidRunReceipt();
}
