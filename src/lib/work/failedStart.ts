// A Run that never got its agent running (#3532): what its record on the
// backend says, and its two ways out. Trying again goes on with the same Run;
// removing ends it, and its worktree and branch stay.
import type { StartStepFailure } from "@/lib/agents/startStepWords";
import { t } from "@/lib/i18n";
import { createRunRequester, invalidRunReceipt, parseReceiptLifecycle } from "@/lib/ipc/dureAgentRun";
import { dureBackendCapabilityMissing, dureBackendRefused } from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { isDureDomainIdV1 } from "@/lib/ipc/dureProtocolIdentity";
import { asRecord } from "@/lib/payloadGuards";
import { directConversations } from "@/lib/team/direct/appDirectConversations";

export interface FailedStart {
	readonly agentId: string;
	readonly name: string;
	readonly operationId: string;
	/** The step that failed. A start that was cut off names none. */
	readonly step?: StartStepFailure;
	readonly authority: DureBackendRouteAuthorityV1;
	readonly planToken: string;
	readonly lastSequence: number;
	/** Where its first message is kept; absent when it has none. */
	readonly note?: { readonly conversation: string; readonly seq: number };
}

/** `starting`: it may still be at it. `other`: it has, had or will have no
 * agent that this could say anything of. */
export type StartReading =
	| { readonly is: "failed"; readonly start: FailedStart }
	| { readonly is: "starting" | "other" };

/** A start that recorded nothing for this long was cut off. Its first use of
 * a provider can download that provider's program, which takes minutes. */
const CUT_OFF_MS = 10 * 60_000;

/** The steps before the agent's runtime is recorded. A later one failed with
 * the agent running. */
const BEFORE_RUNTIME: ReadonlySet<string> = new Set(["worktree", "runtime_launch", "structured_launch"]);

const position = (value: unknown): value is number => Number.isSafeInteger(value) && Number(value) >= 1;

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
		typeof request?.agentName !== "string"
	)
		throw invalidRunReceipt();
	let step: StartStepFailure | undefined;
	if (lifecycle.state === "retry_required") {
		const { stage, errorCode, detail } = lifecycle.recovery;
		if (!BEFORE_RUNTIME.has(stage)) return { is: "other" };
		const worktree = asRecord(request.worktree);
		step = {
			stage,
			errorCode,
			...(detail ? { detail } : {}),
			...(typeof request.providerId === "string" ? { providerId: request.providerId } : {}),
			...(worktree?.kind === "dedicated" && typeof worktree.branch === "string" ? { branch: worktree.branch } : {}),
			...(worktree?.kind === "cloud" ? { cloud: true } : {}),
			sameAccount: true,
		};
	} else if (lifecycle.state === "applying" || lifecycle.state === "inspect_before_retry") {
		if (nowMs - Number(receipt.updatedAtMs) < CUT_OFF_MS) return { is: "starting" };
		const completed = Array.isArray(receipt.completed) ? receipt.completed : [];
		// Past its launch, its agent has a runtime.
		if (completed.some((each) => /^(runtime|structured)_launch$/.test(String(asRecord(each)?.stage)))) return { is: "other" };
	} else return { is: "other" };
	const note = asRecord(result.conversation);
	return {
		is: "failed",
		start: {
			agentId,
			name: request.agentName,
			operationId: receipt.operationId,
			...(step ? { step } : {}),
			authority,
			planToken: plan.planToken,
			lastSequence: receipt.lastSequence,
			...(typeof note?.conversation === "string" && position(note.seq)
				? { note: { conversation: note.conversation, seq: note.seq } }
				: {}),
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
