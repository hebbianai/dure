import { pageWork } from "@/lib/workspace/performance/pageWork";
import { parseAgentProgress } from "@/lib/agents/agentProgress";
import { parseAgentApprovalRequest } from "@/lib/agents/approvalRequest";
import { parseHeldDraft, parseHeldPrompts } from "@/lib/agents/heldPrompts";
import { parseInputReason } from "@/lib/agents/inputReason";
import { parseAgentQuestionRequest } from "@/lib/agents/questionRequest";
import { parseStartupGate } from "@/lib/agents/startupGate";
import { parseTerminalTurnFailure } from "@/lib/agents/terminalTurnFailure";
import { parseProgramStatus } from "@/lib/agents/programStatus";
import { PROVIDER_IDS } from "@/lib/agents/providers";
import { isCanonicalDecimalString } from "@/lib/decimalString";
import {
	HmuxStructuredTerminalAttachError,
	isRetryDirective,
	REMOTE_HMUX_HOST_ABSENT,
	StructuredTerminalAttachRetiredError,
} from "@/lib/hmux/failure/structuredTerminalAttachFailure";
import { HMUX_LOCAL_SHELL_WORKSPACE_ID } from "@/lib/hmux/identity/hmuxProviderSessionSource";
import { requireRemoteHmuxAttachGeneration } from "@/lib/hmux/remote/remoteHmuxAttachGeneration";
import { resolveRemoteHmuxStandaloneController } from "@/lib/hmux/remote/remoteHmuxControllerResolution";
import {
	type HmuxAgentIdentity,
	type HmuxAgentRuntimeState,
	type HmuxStructuredTerminalAccess,
	type HmuxStructuredTerminalAttachAccess,
	type HmuxStructuredTerminalAttachReceipt,
	type HmuxWorkingDirectory,
	hmux,
} from "@/lib/ipc";
import { TERMINAL_STATE_MAX_VIEWPORT_FRAME_PARTS } from "@/lib/terminal/protocol/terminalStateLimits";
import { hasTerminalStateEnvelopeMagic } from "@/lib/terminal/protocol/terminalStateProtocol";
import { createTerminalViewportMultipartAssembler } from "@/lib/terminal/protocol/terminalViewportMultipartAssembler";
import {
	type HmuxPaneBindingV1,
	isRemoteHmuxPaneBinding,
} from "@/lib/terminal/terminalBinding";
import {
	keepUnseenTerminalEnd,
	unseenTerminalEnds,
} from "@/lib/terminal/unseenTerminalEnds";
import type { SshHostConfig } from "@/types";
import { terminalInputLatency } from "./interaction/terminalInputLatency";
import { readTimedTerminalRecord } from "./qa/terminalDeliveryTiming";
import type {
	StructuredTerminalAdapterRecord,
	StructuredTerminalCarrierRecord,
} from "./structuredTerminalRecord";

export type { StructuredTerminalCarrierRecord } from "./structuredTerminalRecord";

export interface StructuredTerminalRecordAttachRequest {
	readonly observerId: string;
	readonly surfaceId: string;
	readonly access: HmuxStructuredTerminalAttachAccess;
	readonly binding: HmuxPaneBindingV1;
	readonly sshHosts: readonly SshHostConfig[];
	/** Native attach API call, after the generation checks. */
	readonly onNativeAttachStarted?: () => void;
	/** Runs synchronously after the exact Hmux attach receipt is available. */
	readonly onAttachReceipt?: (
		receipt: HmuxStructuredTerminalAttachReceipt,
	) => void;
	/** When replacing a painted viewport, require a complete initial frame
	 * unless the Host negotiated a state-only stream. */
	readonly requireInitialViewportFrame?: boolean;
	readonly signal?: AbortSignal;
	readonly isCurrent?: () => boolean;
	/** Whether the person can see a writer's pane now. One that is scrolled up
	 * stays a writer for a while after its Space left the screen. */
	readonly onScreen?: () => boolean;
	/** Whether the surface takes an exit. One that doesn't offers a fresh shell
	 * once an attach is refused, so the refusal has to reach it. */
	readonly takesExit?: boolean;
}

export const STRUCTURED_TERMINAL_INITIAL_DELIVERY_TIMEOUT_MS = 10_000;
const MAX_INITIAL_DELIVERY_RECORDS =
	TERMINAL_STATE_MAX_VIEWPORT_FRAME_PARTS + 2;

export class StructuredTerminalAttachInitialFrameError extends Error {
	readonly code = "structured_terminal_attach_missing_initial_frame";

	constructor() {
		super(
			"structured_terminal_attach_missing_initial_frame: attach receipt did not seed a complete viewport frame",
		);
		this.name = "StructuredTerminalAttachInitialFrameError";
	}
}

class StructuredTerminalAttachInitialDeliveryTimeoutError extends Error {
	readonly code = "structured_terminal_attach_initial_delivery_timeout";

	constructor(expectedRecordCount: number, observedRecordCount: number) {
		super(
			`structured_terminal_attach_initial_delivery_timeout: received ${observedRecordCount} of ${expectedRecordCount} initial delivery records`,
		);
		this.name = "StructuredTerminalAttachInitialDeliveryTimeoutError";
	}
}

/** A free shell needs its bells, command markers and final screen even while
 * hidden. Only agent panes can rely on semantic notifications alone. */
export function structuredTerminalPaneAccess(
	binding: HmuxPaneBindingV1,
	access: HmuxStructuredTerminalAccess,
): HmuxStructuredTerminalAccess | "alerts" {
	return access === "hidden" &&
		(binding.runtime !== "hmux_managed_v1" ||
			binding.workspaceId === HMUX_LOCAL_SHELL_WORKSPACE_ID)
		? "alerts"
		: access;
}

export interface StructuredTerminalRecordAttachment
	extends HmuxStructuredTerminalAttachReceipt {
	/** The Host accepted observation without a viewport revision. */
	readonly runtimeStateOnly: boolean;
	/** Installs the typed receipt before exposing its ordered initial records. */
	startDelivery(): readonly StructuredTerminalCarrierRecord[];
	/** Pulls exactly one decoded transition. Multipart records remain contiguous. */
	readRecord(): Promise<StructuredTerminalCarrierRecord>;
}

/** Resolves only the carrier. Both carriers decode once into the same bounded,
 * typed terminal-state stream before attach delivery can begin. */
export async function attachStructuredTerminalRecords(
	request: StructuredTerminalRecordAttachRequest,
): Promise<StructuredTerminalRecordAttachment> {
	requireCurrentAttachment(request);
	let deliveryStarted = false;
	let receipt: HmuxStructuredTerminalAttachReceipt;
	const { access, binding } = request;
	// Nothing takes the place of a managed shell that ended, or of a shell on a
	// server, so its last lines stay for as often as its pane is shown. Neither
	// can come back: the fence names the managed generation that ended, and a
	// standalone session ends once.
	const irreplaceable =
		request.takesExit === true &&
		(binding.runtime === "hmux_standalone_v1"
			? isRemoteHmuxPaneBinding(binding)
			: binding.runtime === "hmux_managed_v1" &&
				binding.workspaceId === HMUX_LOCAL_SHELL_WORKSPACE_ID &&
				binding.stopFence !== undefined);
	const unseen = () =>
		irreplaceable || access !== "writer" || request.onScreen?.() === false;
	const endKey =
		(irreplaceable || binding.runtime === "hmux_standalone_v1") &&
		(access === "hidden" || access === "alerts" || access === "writer")
			? structuredTerminalAttachmentKey(binding)
			: undefined;
	const end = endKey && unseenTerminalEnds.get(endKey);
	if (end) {
		return {
			...end.receipt,
			runtimeStateOnly: false,
			startDelivery: () => {
				if (deliveryStarted) return [];
				requireCurrentAttachment(request);
				deliveryStarted = true;
				if (!unseen()) unseenTerminalEnds.delete(endKey);
				return end.records;
			},
			readRecord: () =>
				Promise.reject(new StructuredTerminalAttachRetiredError()),
		};
	}
	const carrier = createStructuredTerminalCarrierDecoder();
	// A view holds its latest picture itself, so following it keeps no second.
	const keepEnd =
		endKey &&
		(access !== "writer" || request.onScreen) &&
		keepUnseenTerminalEnd(endKey, unseen, () => receipt);
	const decoder = {
		push(raw: ArrayBuffer) {
			const record = carrier.push(raw);
			if (record && keepEnd) keepEnd(record);
			return record;
		},
	};
	if (!isRemoteHmuxPaneBinding(request.binding)) {
		request.onNativeAttachStarted?.();
		receipt = await hmux.attachStructuredTerminal({
			observerId: request.observerId,
			surfaceId: request.surfaceId,
			sessionId: request.binding.sessionId,
			workspaceId: request.binding.workspaceId,
			access: request.access,
		});
	} else {
		const remote = await resolveRemoteHmuxStandaloneController(
			request.sshHosts,
			request.binding,
		);
		requireCurrentAttachment(request);
		requireRemoteHmuxAttachGeneration(
			remote.session,
			request.binding.runtime === "hmux_managed_v1"
				? request.binding.stopFence
				: undefined,
		);
		if (
			remote.session.sessionClass === "managed" &&
			remote.session.hostLiveness === "absent"
		) {
			// Its Host process is gone, so no attach can work. The pane offers what
			// it offers for an ended session; that asks the Host whether it ended.
			throw new HmuxStructuredTerminalAttachError({
				code: REMOTE_HMUX_HOST_ABSENT,
				message: REMOTE_HMUX_HOST_ABSENT,
				retryDirective: "never",
			});
		}
		request.onNativeAttachStarted?.();
		receipt = await hmux.attachRemoteStructuredTerminal({
			observerId: request.observerId,
			surfaceId: request.surfaceId,
			access: request.access,
			target: remote.target,
			session: remote.session,
		});
	}
	// An earlier cancellation can reach native before its attach reservation.
	// Confirm retirement again after that invocation settles, before departure.
	if (request.signal?.aborted || request.isCurrent?.() === false) {
		await hmux.detachStructuredTerminal(request.observerId);
	}
	requireCurrentAttachment(request);
	request.onAttachReceipt?.(receipt);
	const runtimeStateOnly =
		(access === "hidden" || access === "semantic") &&
		receipt.selectedCapabilities?.includes("agent_runtime_state_only_v1") === true;
	const initialDeliveryRecordCount = receipt.initialDeliveryRecordCount;
	if (
		!Number.isSafeInteger(initialDeliveryRecordCount) ||
		initialDeliveryRecordCount < 0 ||
		initialDeliveryRecordCount > MAX_INITIAL_DELIVERY_RECORDS
	) {
		throw new Error(
			"structured_terminal_attach_initial_delivery_count_invalid",
		);
	}
	const initialRecords: StructuredTerminalCarrierRecord[] = [];
	const initialDeadline =
		Date.now() + STRUCTURED_TERMINAL_INITIAL_DELIVERY_TIMEOUT_MS;
	for (let index = 0; index < initialDeliveryRecordCount; index += 1) {
		const raw = await pullStructuredTerminalRecord(
			request,
			Math.max(0, initialDeadline - Date.now()),
			initialDeliveryRecordCount,
			index,
		);
		const decoded = decoder.push(raw);
		if (decoded) initialRecords.push(decoded);
	}
	requireCurrentAttachment(request);
	return {
		...receipt,
		runtimeStateOnly,
		startDelivery: () => {
			if (deliveryStarted) return [];
			requireCurrentAttachment(request);
			const pending = initialRecords.splice(0, initialRecords.length);
			deliveryStarted = true;
			if (
				request.requireInitialViewportFrame &&
				!runtimeStateOnly &&
				!pending.some(isTerminalAttachFailureRecord) &&
				!pending.some(
					(record) =>
						record.kind === "terminal" &&
						record.decoded.record.body.case === "viewportFrame",
				)
			) {
				throw new StructuredTerminalAttachInitialFrameError();
			}
			return pending;
		},
		readRecord: async () => {
			if (!deliveryStarted) {
				throw new Error("structured_terminal_delivery_not_started");
			}
			if (import.meta.env.MODE === "perf") {
				return readTimedTerminalRecord({
					pull: (onResolved) =>
						pullStructuredTerminalRecord(request, undefined, 0, 0, onResolved),
					decode: (raw) => decoder.push(raw),
					sampleSequence: () =>
						terminalInputLatency.deliverySampleSequence(request.surfaceId),
					now: () => performance.now(),
				});
			}
			for (;;) {
				const decoded = decoder.push(
					await pullStructuredTerminalRecord(request),
				);
				if (decoded) return decoded;
			}
		},
	};
}

async function pullStructuredTerminalRecord(
	request: StructuredTerminalRecordAttachRequest,
	timeoutMs?: number,
	expectedInitialRecords = 0,
	observedInitialRecords = 0,
	onResolved?: () => void,
): Promise<ArrayBuffer> {
	requireCurrentAttachment(request);
	return new Promise<ArrayBuffer>((resolve, reject) => {
		let settled = false;
		let timeout: ReturnType<typeof setTimeout> | undefined;
		const finish = (record?: ArrayBuffer, cause?: unknown) => {
			if (settled) return;
			settled = true;
			if (timeout !== undefined) clearTimeout(timeout);
			request.signal?.removeEventListener("abort", onAbort);
			if (cause !== undefined) reject(cause);
			else if (record !== undefined) resolve(record);
		};
		const onAbort = () =>
			finish(undefined, new StructuredTerminalAttachRetiredError());
		if (request.signal?.aborted || request.isCurrent?.() === false) {
			onAbort();
			return;
		}
		request.signal?.addEventListener("abort", onAbort, { once: true });
		if (timeoutMs !== undefined) {
			timeout = setTimeout(
				() =>
					finish(
						undefined,
						new StructuredTerminalAttachInitialDeliveryTimeoutError(
							expectedInitialRecords,
							observedInitialRecords,
						),
					),
				timeoutMs,
			);
		}
		void hmux.nextStructuredTerminalRecord(request.observerId).then(
			(record) => {
				if (import.meta.env.MODE === "perf" && !settled) onResolved?.();
				finish(record);
			},
			(cause) => finish(undefined, cause),
		);
	});
}

function isTerminalAttachFailureRecord(
	record: StructuredTerminalCarrierRecord,
): boolean {
	return (
		record.kind === "failure" ||
		(record.kind === "adapter" &&
			(record.record.kind === "closed" ||
				(record.record.kind === "control" &&
					(record.record.body?.kind === "error" ||
						record.record.body?.kind === "exit"))))
	);
}

function createStructuredTerminalCarrierDecoder(): {
	push(record: ArrayBuffer): StructuredTerminalCarrierRecord | undefined;
} {
	const multipart = createTerminalViewportMultipartAssembler();
	const textDecoder = new TextDecoder();
	return {
		push(record) {
			const bytes = new Uint8Array(record);
			if (hasTerminalStateEnvelopeMagic(bytes)) {
				const assembly = multipart.push(bytes);
				if (assembly.status === "pending") return undefined;
				if (assembly.status === "resync_required") {
					return {
						kind: "failure",
						reason: assembly.reason,
						...(assembly.decodeDiagnostic ? { decodeDiagnostic: assembly.decodeDiagnostic } : {}),
						encodedByteLength: 0,
					};
				}
				if (assembly.decoded.record.body.case === "viewportFrame") {
					pageWork.counts["event.terminalFrame"]++;
				}
				return {
					kind: "terminal",
					decoded: assembly.decoded,
					encodedByteLength: record.byteLength,
				};
			}
			if (multipart.discardIncomplete()) {
				return {
					kind: "failure",
					reason:
						"viewport frame batch was interrupted by a control record",
					encodedByteLength: 0,
				};
			}
			try {
				return {
					kind: "adapter",
					record: validateAdapterRecord(
						JSON.parse(textDecoder.decode(bytes)),
					),
					encodedByteLength: record.byteLength,
				};
			} catch {
				return {
					kind: "failure",
					reason:
						"structured terminal adapter sent an invalid control record",
					encodedByteLength: 0,
				};
			}
		},
	};
}

function validateAdapterRecord(
	value: unknown,
): StructuredTerminalAdapterRecord {
	if (!isObject(value) || typeof value.kind !== "string") {
		throw new Error("adapter record kind is missing");
	}
	if (value.kind === "agent_identity") {
		return {
			kind: "agent_identity",
			identity: validateAgentIdentity(value.identity),
		};
	}
	if (value.kind === "agent_runtime_state") {
		const state = validateAgentRuntimeState(value.state);
		const heldDraft = state.heldPrompts
			? parseHeldDraft(value.heldDraft)
			: undefined;
		return {
			kind: "agent_runtime_state",
			state,
			...(heldDraft ? { heldDraft } : {}),
		};
	}
	if (value.kind === "working_directory") {
		return {
			kind: "working_directory",
			workingDirectory: validateWorkingDirectory(value.workingDirectory),
		};
	}
	if (value.kind === "provider_conversation_identity") {
		if (!isObject(value.identity)) throw new Error("identity is missing");
		for (const field of [
			"sessionId",
			"workspaceId",
			"runnerPrincipal",
			"runnerInstance",
			"channelEpoch",
			"hostInstanceId",
			"terminalEpoch",
			"revision",
			"observedThroughOutputSeq",
			"providerId",
			"conversationId",
		]) {
			if (typeof value.identity[field] !== "string" || !value.identity[field]) {
				throw new Error(`identity ${field} is invalid`);
			}
		}
		if (
			value.identity.source !== "launch_request" &&
			value.identity.source !== "provider_event"
		) {
			throw new Error("identity source is invalid");
		}
		return value as StructuredTerminalAdapterRecord;
	}
	if (value.kind === "closed") {
		if (typeof value.code !== "string" || !value.code) {
			throw new Error("closed code is invalid");
		}
		if (typeof value.message !== "string" || !value.message) {
			throw new Error("closed message is invalid");
		}
		// Required, not defaulted: a missing posture means the adapter and this
		// bundle disagree, and guessing "permanent" would hide that behind a
		// plausible-looking pane error.
		if (!isRetryDirective(value.retryDirective)) {
			throw new Error("closed retry directive is invalid");
		}
		return value as StructuredTerminalAdapterRecord;
	}
	if (value.kind === "control") {
		if (!isObject(value.body)) throw new Error("control body is invalid");
		if (typeof value.body.kind !== "string" || !value.body.kind) {
			throw new Error("control kind is invalid");
		}
		if (
			value.body.message !== undefined &&
			typeof value.body.message !== "string"
		) {
			throw new Error("control message is invalid");
		}
		return value as StructuredTerminalAdapterRecord;
	}
	throw new Error("adapter record kind is unsupported");
}

function validateAgentIdentity(value: unknown): HmuxAgentIdentity {
	if (!isObject(value)) throw new Error("agent identity is missing");
	if (typeof value.terminalEpoch !== "string" || !value.terminalEpoch) {
		throw new Error("agent identity terminal epoch is invalid");
	}
	if (!isCanonicalDecimalString(value.observedThroughOutputSeq)) {
		throw new Error("agent identity output sequence is invalid");
	}
	const agent =
		value.agent === null
			? null
			: PROVIDER_IDS.find((provider) => provider === value.agent);
	if (agent === undefined) {
		throw new Error("agent identity provider is invalid");
	}
	if (value.source !== "process_inspection") {
		throw new Error("agent identity source is invalid");
	}
	return {
		terminalEpoch: value.terminalEpoch,
		observedThroughOutputSeq: value.observedThroughOutputSeq,
		agent,
		source: value.source,
	};
}

/** What Linux appends to the folder of a process once that folder is removed. */
const REMOVED_FOLDER_SUFFIX = / \(deleted\)$/;

function validateWorkingDirectory(value: unknown): HmuxWorkingDirectory {
	if (!isObject(value)) throw new Error("working directory is missing");
	if (typeof value.terminalEpoch !== "string" || !value.terminalEpoch) {
		throw new Error("working directory terminal epoch is invalid");
	}
	if (!isCanonicalDecimalString(value.observedThroughOutputSeq)) {
		throw new Error("working directory output sequence is invalid");
	}
	if (typeof value.path !== "string" || !value.path) {
		throw new Error("working directory path is invalid");
	}
	if (
		value.source !== "launch_fallback" &&
		value.source !== "osc7" &&
		value.source !== "process_inspection"
	) {
		throw new Error("working directory source is invalid");
	}
	return {
		terminalEpoch: value.terminalEpoch,
		observedThroughOutputSeq: value.observedThroughOutputSeq,
		path:
			value.source === "process_inspection"
				? value.path.replace(REMOVED_FOLDER_SUFFIX, "")
				: value.path,
		source: value.source,
	};
}

/** A Host's runtime state as this app reads it from the wire, or a throw for
 * one it cannot. The shared table of Host readings runs through it
 * (`hostReadings.test.ts`), so every reading there is one this app takes. */
export function validateAgentRuntimeState(
	value: unknown,
): HmuxAgentRuntimeState {
	if (!isObject(value)) throw new Error("agent runtime state is missing");
	if (typeof value.terminalEpoch !== "string" || !value.terminalEpoch) {
		throw new Error("agent runtime terminal epoch is invalid");
	}
	if (!isCanonicalDecimalString(value.revision, { nonZero: true })) {
		throw new Error("agent runtime revision is invalid");
	}
	if (!isCanonicalDecimalString(value.observedThroughOutputSeq)) {
		throw new Error("agent runtime output sequence is invalid");
	}
	if (
		value.lifecycle !== "starting" &&
		value.lifecycle !== "running" &&
		value.lifecycle !== "exited"
	) {
		throw new Error("agent runtime lifecycle is invalid");
	}
	if (value.activity !== "working" && value.activity !== "waiting") {
		throw new Error("agent runtime activity is invalid");
	}
	if (
		value.attention !== "none" &&
		value.attention !== "input_required" &&
		value.attention !== "approval_required" &&
		value.attention !== "error"
	) {
		throw new Error("agent runtime attention is invalid");
	}
	if (
		value.source !== "provider_event" &&
		value.source !== "orchestration_event" &&
		value.source !== "controller_input" &&
		value.source !== "process_lifecycle"
	) {
		throw new Error("agent runtime source is invalid");
	}
	if (
		value.turnCompletedCount !== undefined &&
		!isCanonicalDecimalString(value.turnCompletedCount)
	) {
		throw new Error("agent runtime completion count is invalid");
	}
	if (value.attention === "none") {
		if (value.attentionId !== undefined && value.attentionId !== null) {
			throw new Error("agent runtime none attention has an id");
		}
	} else if (
		value.activity !== "waiting" ||
		typeof value.attentionId !== "string" ||
		!value.attentionId
	) {
		throw new Error("agent runtime attention episode is invalid");
	}
	if (
		value.lifecycle === "exited" &&
		(value.activity !== "waiting" || value.attention !== "none")
	) {
		throw new Error("agent runtime exited state is invalid");
	}
	const progress = parseAgentProgress(value.progress);
	const programStatus = parseProgramStatus(value.programStatus);
	const approvalRequest =
		value.attention === "approval_required"
			? parseAgentApprovalRequest(value.approvalRequest)
			: undefined;
	const startupGate = parseStartupGate(value);
	const questionRequest =
		value.lifecycle === "running" &&
		value.attention === "input_required" &&
		!startupGate
			? parseAgentQuestionRequest(value.questionRequest)
			: undefined;
	const heldPrompts =
		value.lifecycle === "running"
			? parseHeldPrompts(value.heldPrompts)
			: undefined;
	const inputReason = parseInputReason(value, heldPrompts);
	const turnFailure = parseTerminalTurnFailure(value);
	return {
		terminalEpoch: value.terminalEpoch,
		revision: value.revision,
		observedThroughOutputSeq: value.observedThroughOutputSeq,
		lifecycle: value.lifecycle,
		activity: value.activity,
		attention: value.attention,
		...(typeof value.attentionId === "string"
			? {
					attentionId: value.attentionId,
					...(Number.isSafeInteger(value.attentionSinceUnixMs)
						? { attentionSinceUnixMs: value.attentionSinceUnixMs as number }
						: {}),
				}
			: {}),
		...(value.lifecycle === "running" && Number.isSafeInteger(value.compactingSinceUnixMs)
			? { compactingSinceUnixMs: value.compactingSinceUnixMs as number }
			: {}),
		...(value.lifecycle === "running" && value.activity === "working" && value.backgroundWork !== true &&
			typeof value.quietSinceUnixMs === "number" && Number.isSafeInteger(value.quietSinceUnixMs) && value.quietSinceUnixMs > 0
			? { quietSinceUnixMs: value.quietSinceUnixMs }
			: {}),
		source: value.source,
		...(progress ? { progress } : {}),
		...(programStatus ? { programStatus } : {}),
		...(typeof value.turnCompletedCount === "string"
			? { turnCompletedCount: value.turnCompletedCount }
			: {}),
		...(value.backgroundWork === true && value.activity === "working"
			? {
					backgroundWork: true as const,
					...(value.scheduledOnly === true
						? { scheduledOnly: true as const }
						: {}),
				}
			: {}),
		...(approvalRequest ? { approvalRequest } : {}),
		...(questionRequest ? { questionRequest } : {}),
		...(heldPrompts ? { heldPrompts } : {}),
		...(startupGate ? { startupGate } : {}),
		...(inputReason ? { inputReason } : {}),
		...(turnFailure ? { turnFailure } : {}),
	};
}

function isObject(value: unknown): value is Record<string, unknown> {
	return typeof value === "object" && value !== null;
}

function requireCurrentAttachment(
	request: StructuredTerminalRecordAttachRequest,
): void {
	if (request.signal?.aborted || request.isCurrent?.() === false) {
		throw new StructuredTerminalAttachRetiredError();
	}
}

export function structuredTerminalAttachmentKey(
	binding: HmuxPaneBindingV1,
): string {
	const stopFence =
		"stopFence" in binding && binding.stopFence
			? [
					binding.stopFence.runnerPrincipal,
					binding.stopFence.runnerInstance,
					binding.stopFence.channelEpoch,
					binding.stopFence.hostInstanceId,
					binding.stopFence.terminalEpoch,
				].join("\u001f")
			: "";
	return [
		binding.schemaVersion,
		binding.runtime,
		binding.source,
		binding.hostId,
		binding.sessionId,
		"workspaceId" in binding ? binding.workspaceId : "",
		"commandBridgeNonce" in binding ? binding.commandBridgeNonce : "",
		stopFence,
	].join("\u001e");
}
