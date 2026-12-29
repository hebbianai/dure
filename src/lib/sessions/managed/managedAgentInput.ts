import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import {
	appendAgentChatDraft,
	type PreparedAgentChatDraftTarget,
	prepareAgentChatDraftTarget,
} from "@/lib/agents/chat/agentChatDraftInput";
import { sendAgentChatMessage } from "@/lib/agents/chat/agentChatSessionRuntime";
import {
	type AgentStructuredInteractionProfileV1,
	normalizeAgentInteractionProfileV1,
} from "@/lib/agents/chat/agentInteractionProfile";
import {
	type HmuxAgentTarget,
	resolveAgentByName,
	resolveHmuxAgentTarget,
} from "@/lib/hmux/identity/hmuxAgentTarget";
import {
	type HmuxExactInputTarget,
	resolveHmuxAgentInputTarget,
	resolveHmuxExactInputTarget,
	revalidateHmuxExactInputTarget,
} from "@/lib/hmux/identity/hmuxExactInputTarget";
import { requireRemoteHmuxAttachGeneration } from "@/lib/hmux/remote/remoteHmuxAttachGeneration";
import { resolveRemoteHmuxStandaloneController } from "@/lib/hmux/remote/remoteHmuxControllerResolution";
import {
	type HmuxCommandInputReceipt,
	type HmuxInitialAgentPromptReceipt,
	hmux,
	remoteHmuxCommandInput,
	remoteHmuxInitialAgentPrompt,
} from "@/lib/ipc";
import {
	type ManagedAgentInputDeliveryState,
	ManagedAgentInputError,
} from "@/lib/sessions/managed/managedAgentInputError";
import { resolveLegacyAgentPaneTarget } from "@/lib/sessions/managed/managedAgentTarget";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import {
	sameHmuxManagedLaunchBinding,
	sameRemoteManagedBinding,
} from "@/lib/terminal/managedBindingEquality";
import { structuredTerminalAttachmentKey } from "@/lib/terminal/structuredTerminalRecordAdapter";
import {
	type HmuxPaneBindingV1,
	isRemoteHmuxPaneBinding,
} from "@/lib/terminal/terminalBinding";
import {
	type AgentPaneSelection,
	resolveNamedAgentPaneSelection,
	revalidateAgentPaneSelection,
} from "@/lib/workspace/pane/agentPaneSelection";
import { PaneCommandError } from "@/lib/workspace/pane/paneCommandError";
import type { PaneOwner } from "@/lib/workspace/pane/paneOwnership";
import { useStore } from "@/store";
import type { Agent } from "@/types";

export const MAX_MANAGED_AGENT_INPUT_BYTES = 48 * 1024;
/** Upper bound of one Host wait for a user's unsubmitted draft. */
const MAX_DRAFT_GUARD_WAIT_MS = 60_000;

interface PreparedHmuxAgentInput extends PreparedExactHmuxInput {
	kind: "hmux";
}

/** A structured chat agent has no terminal: input is a chat message sent
 * through the same session controller the composer uses. */
interface PreparedStructuredAgentInput {
	kind: "structured";
	agent: Agent;
	selection: AgentPaneSelection;
	profile: AgentStructuredInteractionProfileV1;
	text: string;
	byteLength: number;
}

export type PreparedManagedAgentInput =
	| PreparedHmuxAgentInput
	| PreparedStructuredAgentInput
	| {
			kind: "structured_draft";
			target: PreparedAgentChatDraftTarget;
			targetPanelId?: string;
			text: string;
			byteLength: number;
			enter: false;
	  };

export interface PreparedExactHmuxInput {
	target: HmuxExactInputTarget;
	text: string;
	byteLength: number;
	enter: boolean;
	/** Set for automated sends, which must not merge into the user's draft. */
	draftGuardWaitMs?: number;
}

export interface ManagedAgentInputResult {
	agentId: string;
	name: string;
	panelId: string;
	sessionId: string;
	workspaceId: string;
	byteLength: number;
	enter: boolean;
	receipt: HmuxCommandInputReceipt;
}

export interface ExactHmuxInputResult extends ManagedAgentInputResult {
	hostId: string;
}

interface StructuredAgentInputResultIdentity {
	agentId: string;
	name: string;
	panelId: string;
	sessionId: string;
	byteLength: number;
}
export type StructuredAgentInputResult = StructuredAgentInputResultIdentity &
	(
		| {
				enter: true;
				receipt: {
					kind: "structured_chat";
					delivery: "sent" | "steered" | "queued";
				};
		  }
		| {
				enter: false;
				receipt: { kind: "structured_chat"; delivery: "drafted" };
		  }
	);

function inputPayload(params: Record<string, unknown>) {
	if (typeof params.text !== "string") {
		throw new PaneCommandError("invalid_request", "text must be a string");
	}
	if (params.enter !== undefined && typeof params.enter !== "boolean") {
		throw new PaneCommandError("invalid_request", "enter must be a boolean");
	}
	const enter = params.enter !== false;
	if (!params.text && !enter) {
		throw new PaneCommandError("invalid_request", "input must not be empty");
	}
	const byteLength =
		new TextEncoder().encode(params.text).byteLength + (enter ? 1 : 0);
	if (byteLength > MAX_MANAGED_AGENT_INPUT_BYTES) {
		throw new ManagedAgentInputError(
			"input_too_large",
			`Hmux input exceeds ${MAX_MANAGED_AGENT_INPUT_BYTES} bytes`,
		);
	}
	const draftGuardWaitMs = params.draftGuardWaitMs;
	if (
		draftGuardWaitMs !== undefined &&
		(typeof draftGuardWaitMs !== "number" ||
			!Number.isInteger(draftGuardWaitMs) ||
			draftGuardWaitMs < 0 ||
			draftGuardWaitMs > MAX_DRAFT_GUARD_WAIT_MS)
	) {
		throw new PaneCommandError(
			"invalid_request",
			`draftGuardWaitMs must be an integer from 0 to ${MAX_DRAFT_GUARD_WAIT_MS}`,
		);
	}
	return {
		text: params.text,
		byteLength,
		enter,
		...(draftGuardWaitMs === undefined ? {} : { draftGuardWaitMs }),
	};
}

export function prepareManagedAgentInput(
	params: Record<string, unknown>,
): PreparedManagedAgentInput {
	if (typeof params.name !== "string") {
		throw new PaneCommandError("invalid_request", "name is required");
	}
	if (
		params.targetPanelId !== undefined &&
		typeof params.targetPanelId !== "string"
	) {
		throw new PaneCommandError(
			"invalid_request",
			"targetPanelId must be a string",
		);
	}
	const targetPanelId =
		typeof params.targetPanelId === "string" && params.targetPanelId.trim()
			? params.targetPanelId.trim()
			: undefined;
	const agent = resolveAgentByName(params.name);
	const profile = agent.interactionProfile;
	if (params.expectedInteractionProfile !== undefined) {
		const expected = normalizeAgentInteractionProfileV1(
			params.expectedInteractionProfile,
		);
		if (!expected)
			throw new PaneCommandError(
				"invalid_request",
				"The expected interaction profile is invalid.",
			);
		if (
			profile?.kind !== "structured_protocol" ||
			profile.backendProfileId !== expected.backendProfileId ||
			profile.interactionSessionId !== expected.interactionSessionId
		) {
			throw new PaneCommandError(
				"pane_changed",
				"The structured input recipient changed since it was selected.",
			);
		}
	}
	if (profile?.kind === "structured_protocol") {
		const payload = inputPayload(params);
		if (!payload.enter) {
			return {
				kind: "structured_draft",
				target: prepareAgentChatDraftTarget(agent),
				targetPanelId,
				...payload,
				enter: false,
			};
		}
		if (!payload.text.trim()) {
			throw new PaneCommandError(
				"invalid_request",
				"chat input must not be empty",
			);
		}
		return {
			kind: "structured",
			agent,
			selection: resolveNamedAgentPaneSelection(agent.id, targetPanelId),
			profile,
			text: payload.text,
			byteLength: payload.byteLength,
		};
	}
	return {
		kind: "hmux",
		...prepareHmuxInputForTarget(
			resolveHmuxAgentInputTarget(agent.id, targetPanelId),
			params,
		),
	};
}

export function prepareExactHmuxInput(
	params: Record<string, unknown>,
): PreparedExactHmuxInput {
	return prepareHmuxInputForTarget(
		resolveHmuxExactInputTarget(params.target),
		params,
	);
}

/** Validate the final payload while retaining the recipient chosen before
 * asynchronous file preparation. Execution rechecks that exact recipient. */
export function prepareHmuxInputForTarget(
	target: HmuxExactInputTarget,
	params: Record<string, unknown>,
): PreparedExactHmuxInput {
	return { target, ...inputPayload(params) };
}

function rethrowCommandInputFailure(error: unknown): never {
	if (error && typeof error === "object") {
		const failure = error as Record<string, unknown>;
		if (
			typeof failure.code === "string" &&
			failure.code &&
			typeof failure.message === "string"
		) {
			const wrapped = new ManagedAgentInputError(failure.code, failure.message);
			wrapped.deliveryState = commandDeliveryState(failure.deliveryState);
			wrapped.bodyDelivered =
				wrapped.deliveryState === "body_written_submit_unknown";
			throw wrapped;
		}
	}
	throw error;
}

function initialPromptFailure(error: unknown): ManagedAgentInputError | null {
	if (!error || typeof error !== "object") return null;
	const failure = error as Record<string, unknown>;
	if (
		typeof failure.code !== "string" ||
		!failure.code ||
		typeof failure.message !== "string"
	) {
		return null;
	}
	const wrapped = new ManagedAgentInputError(failure.code, failure.message);
	wrapped.deliveryState =
		failure.deliveryState === "not_written" ? "not_written" : "unknown";
	return wrapped;
}

function rethrowInitialAgentPromptFailure(error: unknown): never {
	throw initialPromptFailure(error) ?? error;
}

function notWrittenBeforeDispatch(
	error: unknown,
	fallbackCode: string,
): ManagedAgentInputError {
	const candidate = error as { code?: unknown; message?: unknown };
	const message = typeof candidate?.message === "string" ? candidate.message : String(error);
	// The local catalog selector throws its reason as the message.
	const reason = /^(?:remote_hmux_(?:session_not_found|host_not_registered)|hmux_ssh_\w+)\b/.exec(message)?.[0];
	const wrapped = new ManagedAgentInputError(
		typeof candidate?.code === "string" ? candidate.code : reason ?? fallbackCode,
		message,
	);
	wrapped.beforeDispatch = true;
	wrapped.deliveryState = "not_written";
	return wrapped;
}

function commandDeliveryState(value: unknown): ManagedAgentInputDeliveryState {
	return value === "not_written" || value === "body_written_submit_unknown"
		? value
		: "unknown";
}

/** Any session an input can go to: an agent's, or a free terminal's. */
type HmuxInputRecipient = Pick<HmuxAgentTarget, "binding">;

async function sendLocalCommandInput(
	target: HmuxInputRecipient,
	text: string,
	submit: boolean,
	draftGuardWaitMs?: number,
	automated?: boolean,
): Promise<HmuxCommandInputReceipt> {
	const binding = target.binding;
	if (binding.source !== "local") {
		throw new PaneCommandError(
			"invalid_request",
			"local Hmux command input requires a local binding",
		);
	}
	const expectedFence =
		binding.runtime === "hmux_managed_v1" ? binding.stopFence : undefined;
	if (binding.runtime === "hmux_managed_v1" && !expectedFence) {
		throw new PaneCommandError(
			"pane_changed",
			"managed Hmux command input requires a complete generation fence",
		);
	}
	const receipt = await hmux
		.commandInput({
			sessionId: binding.sessionId,
			workspaceId: binding.workspaceId,
			expectedFence,
			text,
			submit,
			...(draftGuardWaitMs === undefined ? {} : { draftGuardWaitMs }),
			...(automated ? { automated: true } : {}),
		})
		.catch(rethrowCommandInputFailure);
	return receipt;
}

/**
 * Writes command input to the Host that runs a target: this computer's, or
 * one over SSH. A remote write resolves its route first and then reads the
 * target again, so a binding that moved meanwhile is refused instead of
 * written. `resolve` returns the current target or throws when it no longer
 * is the caller's.
 */
async function sendCommandInput<Target extends HmuxInputRecipient>(
	resolve: () => Target,
	input: {
		text: string;
		submit: boolean;
		draftGuardWaitMs?: number;
		automated?: boolean;
	},
): Promise<{ target: Target; receipt: HmuxCommandInputReceipt }> {
	const target = resolve();
	if (!isRemoteHmuxPaneBinding(target.binding)) {
		const receipt = await sendLocalCommandInput(
			target,
			input.text,
			input.submit,
			input.draftGuardWaitMs,
			input.automated,
		);
		return { target, receipt };
	}
	let resolution: Awaited<ReturnType<typeof resolveRemoteHmuxStandaloneController>>;
	let current: Target;
	try {
		resolution = await resolveRemoteHmuxStandaloneController(
			useStore.getState().sshHosts,
			target.binding,
		);
		current = resolve();
		if (!isRemoteHmuxPaneBinding(current.binding)) {
			throw new PaneCommandError(
				"pane_changed",
				"Hmux pane changed while resolving its remote fence",
			);
		}
		requireRemoteHmuxAttachGeneration(
			resolution.session,
			current.binding.runtime === "hmux_managed_v1"
				? current.binding.stopFence
				: undefined,
		);
	} catch (error) {
		if (error instanceof PaneCommandError) throw error;
		throw notWrittenBeforeDispatch(error, "remote_hmux_session_unavailable");
	}
	const receipt = await remoteHmuxCommandInput({
		target: resolution.target,
		session: resolution.session,
		text: input.text,
		submit: input.submit,
		...(input.draftGuardWaitMs === undefined
			? {}
			: { draftGuardWaitMs: input.draftGuardWaitMs }),
		...(input.automated ? { automated: true } : {}),
	}).catch(rethrowCommandInputFailure);
	return { target: current, receipt };
}

/** Command input for the session a pane shows, named by its attachment key.
 * `binding` reads what the pane shows now: one that turned to another session
 * meanwhile is refused. */
export async function sendHmuxPaneCommandInput(
	attachmentKey: string,
	binding: () => HmuxPaneBindingV1 | undefined,
	text: string,
	submit: boolean,
	options?: { automated?: boolean },
): Promise<void> {
	await sendCommandInput(
		() => {
			const current = binding();
			if (
				!current ||
				current.runtime === "hmux_session_v1" ||
				structuredTerminalAttachmentKey(current) !== attachmentKey
			) {
				throw new PaneCommandError(
					"pane_changed",
					"The pane's session changed before the input was sent",
				);
			}
			return { binding: current };
		},
		{ text, submit, automated: options?.automated },
	);
}

/** Whether a failed command input certainly wrote nothing: its recipient
 * changed before the write, or the Host refused it. */
export function agentInputNotWritten(error: unknown): boolean {
	return (
		error instanceof PaneCommandError ||
		(error instanceof ManagedAgentInputError &&
			error.deliveryState === "not_written")
	);
}

/** Provider-neutral one-shot command input for Hmux Agents, local or on an SSH
 * Host. Callers pass semantic text and submit separately; the shared Hmux
 * client owns ordering, the provider-read boundary, and both final receipts.
 * Automated input passes `draftGuardWaitMs`, so it never merges into what the
 * person types. */
export async function sendHmuxAgentCommandInput(
	agent: Agent,
	text: string,
	submit: boolean,
	draftGuardWaitMs?: number,
	options?: { automated?: boolean },
): Promise<HmuxCommandInputReceipt> {
	const observed = agent.runtimeBinding;
	const conversation = managedConversationId(agent);
	const resolve = () => {
		const current = resolveHmuxAgentTarget(agent.id);
		if (
			(observed?.runtime !== "hmux_managed_v1" &&
				observed?.runtime !== "hmux_standalone_v1") ||
			observed.source !== current.binding.source ||
			observed.hostId !== current.binding.hostId ||
			observed.sessionId !== current.binding.sessionId ||
			observed.workspaceId !== current.binding.workspaceId ||
			(observed.runtime === "hmux_managed_v1" && observed.source === "ssh" && observed.backendProfileId === undefined &&
				(!sameRemoteManagedBinding(current.binding, observed) ||
					(conversation && managedConversationId(current.agent) !== conversation))) ||
			current.agent.sessionId !== agent.sessionId
		) {
			throw new PaneCommandError(
				"pane_changed",
				"Hmux Agent binding changed before command input dispatch",
			);
		}
		return current;
	};
	return (
		await sendCommandInput(resolve, {
			text,
			submit,
			draftGuardWaitMs,
			automated: options?.automated,
		})
	).receipt;
}

/** Delivers the first managed-agent turn as one Host-admitted compound write.
 * This is intentionally separate from ordinary steering and cannot target a
 * standalone session. */
export async function sendHmuxInitialAgentPrompt(
	agent: Agent,
	prompt: string,
	expectedConversation?: { providerId: string; conversationId: string },
): Promise<HmuxInitialAgentPromptReceipt> {
	const launchBinding = agent.runtimeBinding;
	if (launchBinding?.runtime !== "hmux_managed_v1") {
		throw notWrittenBeforeDispatch(
			new Error("initial agent prompt requires a managed Hmux session"),
			"hmux_initial_agent_prompt_requires_managed",
		);
	}

	let current: HmuxAgentTarget;
	try {
		current = resolveHmuxAgentTarget(agent.id);
	} catch (error) {
		throw notWrittenBeforeDispatch(error, "hmux_input_target_unavailable");
	}

	if (isRemoteHmuxPaneBinding(launchBinding)) {
		const conversation = managedConversationId(agent);
		const sameTarget = () => sameRemoteManagedBinding(current.binding, launchBinding) &&
			(!expectedConversation || (
				expectedConversation.providerId === current.agent.provider &&
				expectedConversation.conversationId === conversation
			)) &&
			(!conversation || managedConversationId(current.agent) === conversation);
		if (!sameTarget()) {
			throw notWrittenBeforeDispatch(
				new Error("remote managed Hmux generation changed before dispatch"),
				"pane_changed",
			);
		}
		let resolution: Awaited<
			ReturnType<typeof resolveRemoteHmuxStandaloneController>
		>;
		try {
			resolution = await resolveRemoteHmuxStandaloneController(
				useStore.getState().sshHosts,
				launchBinding,
			);
			current = resolveHmuxAgentTarget(agent.id);
		} catch (error) {
			throw notWrittenBeforeDispatch(error, "remote_hmux_session_unavailable");
		}
		if (!sameTarget() ||
			(expectedConversation && resolution.session.providerId !== expectedConversation.providerId)) {
			throw notWrittenBeforeDispatch(
				new Error(
					"remote managed Hmux generation changed during route resolution",
				),
				"pane_changed",
			);
		}
		try {
			requireRemoteHmuxAttachGeneration(
				resolution.session,
				launchBinding.stopFence,
			);
		} catch (error) {
			throw notWrittenBeforeDispatch(
				error,
				"remote_hmux_managed_generation_unavailable",
			);
		}
		const receipt = await remoteHmuxInitialAgentPrompt({
			target: resolution.target,
			session: resolution.session,
			prompt,
			...(expectedConversation && { expectedConversation }),
		}).catch(rethrowInitialAgentPromptFailure);
		// Only a fresh launch can leave its first prompt with the Host.
		if (expectedConversation && receipt.held) {
			throw new ManagedAgentInputError(
				"remote_hmux_initial_agent_prompt_receipt_invalid",
				"The Host held a prompt for an existing conversation.",
			);
		}
		return receipt;
	}

	if (
		expectedConversation ||
		!sameHmuxManagedLaunchBinding(current.binding, launchBinding) ||
		!launchBinding.stopFence
	) {
		throw notWrittenBeforeDispatch(
			new Error("managed Hmux generation changed before dispatch"),
			"pane_changed",
		);
	}
	return hmux
		.initialAgentPrompt({
			sessionId: launchBinding.sessionId,
			workspaceId: launchBinding.workspaceId,
			expectedFence: launchBinding.stopFence,
			prompt,
		})
		.catch(rethrowInitialAgentPromptFailure);
}

export async function executeManagedAgentInput(
	prepared: PreparedManagedAgentInput,
	draftPane?: PaneOwner,
): Promise<ManagedAgentInputResult | StructuredAgentInputResult> {
	if (prepared.kind === "structured_draft") {
		if (!draftPane)
			throw new PaneCommandError(
				"invalid_request",
				"Draft input requires its observed chat pane.",
			);
		const agent = appendAgentChatDraft(
			prepared.target,
			prepared.text,
			[],
			draftPane,
		);
		return {
			agentId: agent.id,
			name: agent.name,
			panelId: draftPane.panelId,
			sessionId: prepared.target.identity.interactionSessionId,
			byteLength: prepared.byteLength,
			enter: false,
			receipt: { kind: "structured_chat", delivery: "drafted" },
		};
	}
	if (prepared.kind === "structured") {
		revalidateAgentPaneSelection(prepared.selection);
		const { delivery } = await sendAgentChatMessage({
			agentId: prepared.agent.id,
			profile: prepared.profile,
			text: prepared.text,
		});
		return {
			agentId: prepared.agent.id,
			name: prepared.agent.name,
			panelId:
				prepared.selection.kind === "pane"
					? prepared.selection.panelId
					: resolveLegacyAgentPaneTarget(prepared.agent).panelId,
			sessionId: prepared.profile.interactionSessionId,
			byteLength: prepared.byteLength,
			enter: true,
			receipt: { kind: "structured_chat", delivery },
		};
	}
	return executeExactHmuxInput(prepared);
}

export async function executeExactHmuxInput(
	prepared: PreparedExactHmuxInput,
): Promise<ExactHmuxInputResult> {
	const { target: current, receipt } = await sendCommandInput(
		() => revalidateHmuxExactInputTarget(prepared.target),
		{
			text: prepared.text,
			submit: prepared.enter,
			draftGuardWaitMs: prepared.draftGuardWaitMs,
		},
	);
	if (prepared.enter)
		useAgentAttention.getState().armCompletion(current.agent.sessionId);
	return {
		agentId: current.agent.id,
		name: current.agent.name,
		panelId: current.identity.targetPanelId,
		hostId: current.binding.hostId,
		sessionId: current.binding.sessionId,
		workspaceId: current.binding.workspaceId,
		byteLength: prepared.byteLength,
		enter: prepared.enter,
		receipt,
	};
}
