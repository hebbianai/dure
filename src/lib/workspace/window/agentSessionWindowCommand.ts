import { emitTo } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { parseAgentChatInput } from "@/lib/agents/chat/agentChatActionRequests";
import {
	type PreparedAgentChatDraftTarget,
	parseAgentChatDraftTarget,
} from "@/lib/agents/chat/agentChatDraftInput";
import type { AgentChatDraftMoveReceipt } from "@/lib/agents/chat/agentChatDraftMove";
import {
	type AgentChatDraftMoveRequest,
	parseAgentChatDraftMoveRequest,
} from "@/lib/agents/chat/agentChatDraftMoveRequest";
import type { AgentChatDraftRecoveryRequest } from "@/lib/agents/chat/agentChatDraftTypes";
import {
	type AgentChatPaneDropRequest,
	type AgentChatPaneMoveRequest,
	type AgentChatPaneMoveResult,
	isChatPaneMoveResult,
	parseAgentChatPaneDropRequest,
	parseAgentChatPaneMoveRequest,
} from "@/lib/agents/chat/agentChatPaneDropRequest";
import {
	type DroppedFilePayload,
	MAX_EXTERNAL_DROP_BYTES,
	MAX_EXTERNAL_DROP_FILES,
} from "@/lib/files/externalFileDrop";
import type { AgentProjectMovePort } from "@/lib/agents/agentProjectMoveTypes";
import type {
	ChatMoveOutcome,
	NativeAgentViewPort,
	NativeAgentViewV1,
} from "@/lib/agents/chatHandover";
import { t } from "@/lib/i18n";
import { boundedNonEmptyString, isRecord } from "@/lib/payloadGuards";
import { listenWhenReady } from "@/lib/platform/tauriBridge";
import type { AgentSessionChatPaneResult } from "./agentSessionWindowChatPane";
import {
	AgentSessionWindowCommandError,
	type AgentSessionWindowCommandRefusal,
	agentSessionWindowCommandRefusal,
} from "./agentSessionWindowCommandRefusal";
import type { AgentSessionLaunchSelectionResult } from "./agentSessionWindowLaunchSelection";
import {
	type AgentSessionPaneChannelStep,
	agentSessionPaneChannelStep,
	agentSessionPaneChannelStepValid,
	isAgentSessionPaneChannelAction,
} from "./agentSessionWindowPaneChannels";
import {
	type AgentSessionProjectMoveCommand,
	type AgentSessionProjectMoveResult,
	agentSessionProjectMovePort,
	agentSessionProjectMoveStep,
	agentSessionProjectMoveStepValid,
} from "./agentSessionWindowProjectMoveCommand";
import { parseLargeViewSourcePaneOwnerId } from "./largeViewReturnSourceCoordinator";
import {
	type MountedPaneWindow,
	parseMountedPaneWindow,
} from "./mountedPaneWindow";
import { type OpenWindows, tauriOpenWindows } from "./openWindows";

const COMMAND_EVENT = "dure://agent-session/source-command";
const RESULT_EVENT = "dure://agent-session/source-command-result";
const COMMAND_TIMEOUT_MS = 120_000;

/** The window a command went to is not open, or closed before it answered.
 * Nothing there will answer, and what that window held in memory went with
 * it. */
export class AgentSessionWindowClosedError extends Error {
	constructor() {
		super("the window this command was sent to is closed");
	}
}

type AgentSessionCredentialCommand =
	| {
			action: "switch";
			targetCredentialId: string | null;
			/** The person agreed that the accounts share conversations. */
			shareConversations?: true;
			/** End the switch that waits by keeping this login (#3836). */
			keepCurrentLogin?: true;
	  }
	| { action: "apply_pending" }
	| { action: "cancel_pending" };

type AgentSessionForkPresentationCommand = {
	action: "present_fork";
	forkedAgentId: string;
};

const NATIVE_VIEWS: readonly NativeAgentViewV1[] = ["terminal", "conversation"];
const CHAT_HANDOVER_STEPS = ["request", "apply_now", "cancel"] as const;
type AgentSessionChatHandoverStep = (typeof CHAT_HANDOVER_STEPS)[number];

/** The View control's moves, executed where the source pane owns the runtime. */
type AgentSessionViewCommand =
	| { action: "set_native_view"; view: NativeAgentViewV1 }
	| { action: "chat_handover"; step: AgentSessionChatHandoverStep };

export interface AgentSessionDraftAppendRequest {
	readonly target: PreparedAgentChatDraftTarget;
	readonly owner: MountedPaneWindow;
	readonly text: string;
	readonly attachments: readonly DroppedFilePayload[];
}

type AgentSessionDraftAppendCommand = AgentSessionDraftAppendRequest & {
	action: "append_draft";
};

type AgentSessionDraftMoveCommand = AgentChatDraftMoveRequest & {
	action: "draft_move";
};

type AgentSessionPaneMoveCommand = AgentChatPaneMoveRequest & {
	action: "move_chat_pane";
};
type AgentSessionPaneDropCommand = AgentChatPaneDropRequest & {
	action: "drop_chat_pane";
};

type AgentSessionDraftRecoveryCommand = AgentChatDraftRecoveryRequest & {
	action: "recover_chat_draft";
};

type AgentSessionWindowCommand =
	| AgentSessionDraftRecoveryCommand
	| AgentSessionPaneMoveCommand
	| AgentSessionPaneDropCommand
	| AgentSessionDraftMoveCommand
	| AgentSessionCredentialCommand
	| AgentSessionForkPresentationCommand
	| AgentSessionViewCommand
	| AgentSessionProjectMoveCommand
	| AgentSessionPaneChannelStep
	| AgentSessionDraftAppendCommand;

export type AgentSessionCredentialCommandResult =
	| {
			kind: "completed" | "scheduled";
			conversationId: string | null;
	  }
	| { kind: "applied" }
	| { kind: "cancelled"; cancelled: boolean };

export type AgentSessionForkPresentationResult = { kind: "presented" };

type AgentSessionViewCommandResult =
	| { kind: "view_set" }
	| {
			kind: "chat_handover";
			outcome: ChatMoveOutcome | "applied" | "cancelled";
	  };

export type AgentSessionWindowCommandResult =
	| AgentSessionCredentialCommandResult
	| AgentSessionForkPresentationResult
	| AgentSessionViewCommandResult
	| AgentSessionProjectMoveResult
	| AgentSessionLaunchSelectionResult
	| AgentSessionChatPaneResult
	| { kind: "drafted" }
	| AgentChatDraftMoveReceipt
	| AgentChatPaneMoveResult;

/** A command addressed to the window that owns an Agent's source pane. */
type SourcePaneRequest<Command> = Command & {
	agentId: string;
	sourceWindowLabel: string;
	sourcePaneOwnerId: string;
};

export type AgentSessionCredentialCommandRequest =
	SourcePaneRequest<AgentSessionCredentialCommand>;

export type AgentSessionForkPresentationRequest = {
	agentId: string;
	forkedAgentId: string;
	sourceWindowLabel: string;
	sourcePaneOwnerId: string;
};

type AgentSessionViewCommandRequest =
	SourcePaneRequest<AgentSessionViewCommand>;

type CommandPayload = AgentSessionWindowCommand & {
	generation: string;
	agentId: string;
	sourcePaneOwnerId: string;
	replyWindowLabel: string;
	expiresAtMs: number;
};

type ResultPayload =
	| {
			generation: string;
			ok: true;
			result: AgentSessionWindowCommandResult;
	  }
	| ({ generation: string; ok: false; error: string } &
			AgentSessionWindowCommandRefusal);

export interface AgentSessionWindowCommandBackend {
	currentWindowLabel(): string;
	/** The app's windows, to learn that the one a command went to has closed. */
	openWindows(): Pick<OpenWindows, "labels" | "listenChanged">;
	listenCommand(listener: (payload: unknown) => void): Promise<() => void>;
	listenResult(listener: (payload: unknown) => void): Promise<() => void>;
	emitCommand(
		targetWindowLabel: string,
		payload: CommandPayload,
	): Promise<void>;
	emitResult(targetWindowLabel: string, payload: ResultPayload): Promise<void>;
}

const backend: AgentSessionWindowCommandBackend = {
	currentWindowLabel: () => getCurrentWebviewWindow().label,
	openWindows: tauriOpenWindows,
	listenCommand: (listener) =>
		listenWhenReady<unknown>(
			COMMAND_EVENT,
			(event) => listener(event.payload),
			{
				target: {
					kind: "WebviewWindow",
					label: getCurrentWebviewWindow().label,
				},
			},
		),
	listenResult: (listener) =>
		listenWhenReady<unknown>(RESULT_EVENT, (event) => listener(event.payload), {
			target: { kind: "WebviewWindow", label: getCurrentWebviewWindow().label },
		}),
	emitCommand: (targetWindowLabel, payload) =>
		emitTo(
			{ kind: "WebviewWindow", label: targetWindowLabel },
			COMMAND_EVENT,
			payload,
		),
	emitResult: (targetWindowLabel, payload) =>
		emitTo(
			{ kind: "WebviewWindow", label: targetWindowLabel },
			RESULT_EVENT,
			payload,
		),
};

/** Generations and agent, pane owner and credential ids in command payloads. */
function commandId(value: unknown): value is string {
	return boundedNonEmptyString(value, 512);
}

function parseCommand(value: unknown): CommandPayload | undefined {
	if (!value || typeof value !== "object") return undefined;
	const payload = value as Record<string, unknown>;
	if (
		!commandId(payload.generation) ||
		!commandId(payload.agentId) ||
		!commandId(payload.sourcePaneOwnerId) ||
		!boundedNonEmptyString(payload.replyWindowLabel, 128) ||
		typeof payload.expiresAtMs !== "number" ||
		!Number.isFinite(payload.expiresAtMs)
	) {
		return undefined;
	}
	if (payload.action === "recover_chat_draft") {
		const move = parseAgentChatDraftMoveRequest({
			step: "status",
			transfer: payload.transfer,
		});
		return move &&
			move.transfer.target.identity.agentId === payload.agentId &&
			(payload.intent === "finish" || payload.intent === "cancel") &&
			move.transfer.destination.windowLabel === payload.replyWindowLabel
			? ({ ...payload, transfer: move.transfer } as CommandPayload)
			: undefined;
	}
	if (payload.action === "move_chat_pane") {
		const move = parseAgentChatPaneMoveRequest(payload);
		return move &&
			move.target.identity.agentId === payload.agentId &&
			move.destination.windowLabel === payload.replyWindowLabel
			? ({ ...payload, ...move } as CommandPayload)
			: undefined;
	}
	if (payload.action === "drop_chat_pane") {
		const drop = parseAgentChatPaneDropRequest(payload);
		return drop &&
			drop.transfer.target.identity.agentId === payload.agentId &&
			drop.transfer.source.windowLabel === payload.replyWindowLabel
			? ({ ...payload, ...drop } as CommandPayload)
			: undefined;
	}
	if (payload.action === "draft_move") {
		const move = parseAgentChatDraftMoveRequest(payload);
		return move &&
			move.transfer.target.identity.agentId === payload.agentId &&
			move.transfer.source.windowLabel === payload.replyWindowLabel
			? ({ ...payload, ...move } as CommandPayload)
			: undefined;
	}
	if (payload.action === "append_draft") {
		const draft = parseDraftAppend(payload);
		return draft && draft.target.identity.agentId === payload.agentId
			? ({ ...payload, ...draft } as CommandPayload)
			: undefined;
	}
	if (payload.action === "present_fork") {
		return commandId(payload.forkedAgentId)
			? (payload as unknown as CommandPayload)
			: undefined;
	}
	if (payload.action === "set_native_view") {
		return NATIVE_VIEWS.includes(payload.view as NativeAgentViewV1)
			? (payload as unknown as CommandPayload)
			: undefined;
	}
	if (payload.action === "chat_handover") {
		return CHAT_HANDOVER_STEPS.includes(
			payload.step as AgentSessionChatHandoverStep,
		)
			? (payload as unknown as CommandPayload)
			: undefined;
	}
	if (payload.action === "project_move") {
		return agentSessionProjectMoveStepValid(payload)
			? (payload as unknown as CommandPayload)
			: undefined;
	}
	if (isAgentSessionPaneChannelAction(payload.action)) {
		return agentSessionPaneChannelStepValid({ ...payload, action: payload.action })
			? (payload as unknown as CommandPayload)
			: undefined;
	}
	if (payload.action === "switch") {
		if (
			(payload.targetCredentialId !== null &&
				!commandId(payload.targetCredentialId)) ||
			(payload.shareConversations !== undefined &&
				payload.shareConversations !== true) ||
			(payload.keepCurrentLogin !== undefined &&
				payload.keepCurrentLogin !== true)
		) {
			return undefined;
		}
		return payload as unknown as CommandPayload;
	}
	if (
		payload.action !== "apply_pending" &&
		payload.action !== "cancel_pending"
	) {
		return undefined;
	}
	return payload as unknown as CommandPayload;
}

function parseDraftAppend(
	value: AgentSessionDraftAppendRequest | Record<string, unknown>,
): AgentSessionDraftAppendRequest | undefined {
	const target = parseAgentChatDraftTarget(value.target);
	const owner = parseMountedPaneWindow(value.owner);
	if (
		!target ||
		!owner ||
		typeof value.text !== "string" ||
		!Array.isArray(value.attachments) ||
		value.attachments.length > MAX_EXTERNAL_DROP_FILES
	)
		return undefined;
	try {
		parseAgentChatInput(value.text);
	} catch {
		return undefined;
	}
	const attachments: DroppedFilePayload[] = [];
	let totalEncoded = 0;
	for (const file of value.attachments) {
		if (
			!isRecord(file) ||
			!boundedNonEmptyString(file.fileName, 4096) ||
			typeof file.dataB64 !== "string"
		)
			return undefined;
		totalEncoded += file.dataB64.length;
		if (
			totalEncoded >
			4 * Math.ceil(MAX_EXTERNAL_DROP_BYTES / 3) + MAX_EXTERNAL_DROP_FILES * 4
		)
			return undefined;
		attachments.push({ fileName: file.fileName, dataB64: file.dataB64 });
	}
	return { target, owner, text: value.text, attachments };
}

function parseResult(value: unknown): ResultPayload | undefined {
	if (!value || typeof value !== "object") return undefined;
	const payload = value as Record<string, unknown>;
	if (!commandId(payload.generation) || typeof payload.ok !== "boolean") {
		return undefined;
	}
	if (payload.ok) {
		return payload.result && typeof payload.result === "object"
			? (payload as unknown as ResultPayload)
			: undefined;
	}
	return {
		generation: payload.generation,
		ok: false,
		error: boundedNonEmptyString(payload.error, 4_096)
			? payload.error
			: "source window command failed",
		...agentSessionWindowCommandRefusal(payload),
	};
}

function requestAgentSessionWindowCommand(
	request:
		| AgentSessionCredentialCommandRequest
		| (AgentSessionForkPresentationRequest & {
				action: "present_fork";
		  })
		| SourcePaneRequest<
				| AgentSessionViewCommand
				| AgentSessionProjectMoveCommand
				| AgentSessionPaneChannelStep
				| AgentSessionDraftAppendCommand
				| AgentSessionDraftMoveCommand
				| AgentSessionPaneMoveCommand
				| AgentSessionPaneDropCommand
				| AgentSessionDraftRecoveryCommand
		  >,
	transport: AgentSessionWindowCommandBackend,
	now: () => number = Date.now,
): Promise<AgentSessionWindowCommandResult> {
	const generation =
		globalThis.crypto?.randomUUID?.() ??
		`agent-session-${now()}-${Math.random().toString(36).slice(2)}`;
	const expiresAtMs = now() + COMMAND_TIMEOUT_MS;
	let disposed = false;
	let stop: (() => void) | undefined;
	let stopWindows: (() => void) | undefined;
	let timer: ReturnType<typeof setTimeout> | undefined;

	return new Promise<AgentSessionWindowCommandResult>((resolve, reject) => {
		const finish = (settle: () => void) => {
			if (disposed) return;
			disposed = true;
			if (timer) clearTimeout(timer);
			stop?.();
			stopWindows?.();
			settle();
		};
		// A window that is not open answers nothing. The request ends when that
		// is seen, as it starts or as the window closes, instead of after its two
		// minutes (#3635). A list of windows that cannot be read says nothing,
		// and the request waits as it did.
		const windows = transport.openWindows();
		const endIfClosed = async () => {
			const labels = await windows.labels().catch(() => undefined);
			if (labels && !labels.includes(request.sourceWindowLabel))
				finish(() => reject(new AgentSessionWindowClosedError()));
		};
		void windows
			.listenChanged(() => void endIfClosed())
			.then(
				(stopListening) => {
					if (disposed) stopListening();
					else stopWindows = stopListening;
				},
				() => undefined,
			)
			// A window that closed while this subscribed counts too.
			.then(endIfClosed);
		timer = setTimeout(
			() =>
				finish(() =>
					reject(new Error("source window command response timed out")),
				),
			COMMAND_TIMEOUT_MS,
		);
		void transport
			.listenResult((candidate) => {
				const result = parseResult(candidate);
				if (!result || result.generation !== generation) return;
				if (!result.ok) {
					finish(() =>
						reject(new AgentSessionWindowCommandError(result.error, result)),
					);
					return;
				}
				finish(() => resolve(result.result));
			})
			.then((unlisten) => {
				if (disposed) {
					unlisten();
					return;
				}
				stop = unlisten;
				const { sourceWindowLabel, ...command } = request;
				return transport.emitCommand(sourceWindowLabel, {
					...command,
					generation,
					replyWindowLabel: transport.currentWindowLabel(),
					expiresAtMs,
				});
			})
			.catch((error) => finish(() => reject(error)));
	});
}

export function requestAgentSessionCredentialCommand(
	request: AgentSessionCredentialCommandRequest,
	transport: AgentSessionWindowCommandBackend = backend,
	now: () => number = Date.now,
): Promise<AgentSessionCredentialCommandResult> {
	return requestAgentSessionWindowCommand(request, transport, now).then(
		(result) => result as AgentSessionCredentialCommandResult,
	);
}

export function requestAgentSessionForkPresentation(
	request: AgentSessionForkPresentationRequest,
	transport: AgentSessionWindowCommandBackend = backend,
	now: () => number = Date.now,
): Promise<AgentSessionForkPresentationResult> {
	return requestAgentSessionWindowCommand(
		{ ...request, action: "present_fork" },
		transport,
		now,
	).then((result) => result as AgentSessionForkPresentationResult);
}

async function requestAgentSessionViewCommand(
	request: AgentSessionViewCommandRequest,
	transport: AgentSessionWindowCommandBackend = backend,
	now: () => number = Date.now,
): Promise<AgentSessionViewCommandResult> {
	const result = await requestAgentSessionWindowCommand(request, transport, now);
	const expected =
		request.action === "set_native_view" ? "view_set" : "chat_handover";
	if (result.kind !== expected)
		throw new Error("The view command receipt is invalid; the outcome is uncertain.");
	return result as AgentSessionViewCommandResult;
}

/** The source pane a large window presents, as the window remembers it. */
export interface AgentSessionWindowRoute {
	readonly agentId: string;
	readonly sourceWindowLabel: string;
	/** Absent when the window no longer knows its source pane. */
	readonly sourcePaneOwnerId?: string;
}

function sourcePaneRoute(route: AgentSessionWindowRoute) {
	if (!route.sourcePaneOwnerId)
		throw new Error(t("workspace.agentWindow.sourcePaneMissing"));
	return {
		agentId: route.agentId,
		sourceWindowLabel: route.sourceWindowLabel,
		sourcePaneOwnerId: route.sourcePaneOwnerId,
	};
}

/** A large window's account moves, executed by the window that owns the
 * source pane exactly as that pane runs them. */
export function agentSessionWindowCredentialPort(
	route: AgentSessionWindowRoute,
	transport: AgentSessionWindowCommandBackend = backend,
) {
	const send = async (command: AgentSessionCredentialCommand) =>
		requestAgentSessionCredentialCommand(
			{ ...command, ...sourcePaneRoute(route) },
			transport,
		);
	return {
		switch: (
			targetCredentialId: string | null,
			options?: { shareConversations?: true; keepCurrentLogin?: true },
		) => send({ action: "switch", targetCredentialId, ...options }),
		applyPending: () => send({ action: "apply_pending" }),
		cancelPending: () => send({ action: "cancel_pending" }),
	};
}

/** A large window's View control. Every move runs in the window that owns the
 * source pane, through the same handover runtime the pane itself uses; this
 * window then follows the durable Agent the source commits. */
export function agentSessionWindowViewPort(
	route: AgentSessionWindowRoute,
	transport: AgentSessionWindowCommandBackend = backend,
): NativeAgentViewPort {
	const send = async (command: AgentSessionViewCommand) =>
		requestAgentSessionViewCommand(
			{ ...command, ...sourcePaneRoute(route) },
			transport,
		);
	return {
		setView: async (view) => {
			await send({ action: "set_native_view", view });
		},
		requestChat: async () => {
			const result = await send({ action: "chat_handover", step: "request" });
			return result.kind === "chat_handover" &&
				(result.outcome === "scheduled" || result.outcome === "busy")
				? result.outcome
				: "completed";
		},
		applyChatNow: async () => {
			await send({ action: "chat_handover", step: "apply_now" });
		},
		cancelChat: async () => {
			await send({ action: "chat_handover", step: "cancel" });
		},
	};
}

/** A large window's project move. Every step runs in the window that owns the
 * source pane, on the move that window prepared. */
export function agentSessionWindowProjectMovePort(
	route: AgentSessionWindowRoute,
	transport: AgentSessionWindowCommandBackend = backend,
): AgentProjectMovePort {
	return agentSessionProjectMovePort(route.agentId, (command) =>
		requestAgentSessionWindowCommand(
			{ ...command, ...sourcePaneRoute(route) },
			transport,
		),
	);
}

/** Delivers one step of a surface the source pane publishes to the window
 * that owns it (the large window's mirrors in agentSessionWindowPaneMirrors). */
export function requestAgentSessionPaneChannelStep(
	route: AgentSessionWindowRoute,
	command: AgentSessionPaneChannelStep,
	transport: AgentSessionWindowCommandBackend = backend,
): Promise<AgentSessionWindowCommandResult> {
	return requestAgentSessionWindowCommand(
		{ ...command, ...sourcePaneRoute(route) },
		transport,
	);
}

export async function requestAgentSessionDraftAppend(
	request: AgentSessionDraftAppendRequest,
	transport: AgentSessionWindowCommandBackend = backend,
	now: () => number = Date.now,
): Promise<{ kind: "drafted" }> {
	const draft = parseDraftAppend(request);
	if (!draft) throw new Error("The chat draft window request is invalid.");
	const result = await requestAgentSessionWindowCommand(
		{
			...draft,
			action: "append_draft",
			agentId: draft.target.identity.agentId,
			sourceWindowLabel: draft.owner.windowLabel,
			sourcePaneOwnerId: `${draft.owner.desktopId}:${draft.owner.paneId}`,
		},
		transport,
		now,
	);
	if (result.kind !== "drafted")
		throw new Error(
			"The chat draft receipt is invalid; delivery is uncertain.",
		);
	return result;
}

export async function requestAgentSessionDraftMove(
	request: AgentChatDraftMoveRequest,
	transport: AgentSessionWindowCommandBackend = backend,
	now: () => number = Date.now,
): Promise<AgentChatDraftMoveReceipt> {
	const move = parseAgentChatDraftMoveRequest(request);
	if (!move) throw new Error("The chat draft transfer request is invalid.");
	const { transfer } = move;
	const result = await requestAgentSessionWindowCommand(
		{
			...move,
			action: "draft_move",
			agentId: transfer.target.identity.agentId,
			sourceWindowLabel: transfer.destination.windowLabel,
			sourcePaneOwnerId: `${transfer.destination.desktopId}:${transfer.source.paneId}`,
		},
		transport,
		now,
	);
	if (
		result.kind !== "draft_move" ||
		result.id !== transfer.id ||
		result.digest !== transfer.digest ||
		!["staged", "moved", "committed", "aborted"].includes(result.status)
	)
		throw new Error(
			"The chat draft transfer receipt is invalid; delivery is uncertain.",
		);
	return result;
}

export async function requestAgentSessionPaneMove(
	request: AgentChatPaneMoveRequest,
	transport: AgentSessionWindowCommandBackend = backend,
): Promise<AgentChatPaneMoveResult> {
	const move = parseAgentChatPaneMoveRequest(request);
	if (!move) throw new Error("The chat pane move request is invalid.");
	const result = await requestAgentSessionWindowCommand(
		{
			...move,
			action: "move_chat_pane",
			agentId: move.target.identity.agentId,
			sourceWindowLabel: move.source.windowLabel,
			sourcePaneOwnerId: `${move.source.desktopId}:${move.source.paneId}`,
		},
		transport,
	);
	if (!isChatPaneMoveResult(result, move.source.paneId))
		throw new Error(
			"The chat pane move receipt is invalid; the outcome is uncertain.",
		);
	return result;
}

export async function requestAgentSessionPaneDrop(
	request: AgentChatPaneDropRequest,
	transport: AgentSessionWindowCommandBackend = backend,
): Promise<AgentChatPaneMoveResult> {
	const drop = parseAgentChatPaneDropRequest(request);
	if (!drop) throw new Error("The chat pane drop request is invalid.");
	const result = await requestAgentSessionWindowCommand(
		{
			...drop,
			action: "drop_chat_pane",
			agentId: drop.transfer.target.identity.agentId,
			sourceWindowLabel: drop.transfer.destination.windowLabel,
			sourcePaneOwnerId: `${drop.transfer.destination.desktopId}:${drop.transfer.source.paneId}`,
		},
		transport,
	);
	if (
		!isChatPaneMoveResult(result, drop.transfer.source.paneId) ||
		result.id !== drop.transfer.id
	)
		throw new Error(
			"The chat pane drop receipt is invalid; the outcome is uncertain.",
		);
	return result;
}

export async function requestAgentSessionDraftRecovery(
	request: AgentChatDraftRecoveryRequest,
	transport: AgentSessionWindowCommandBackend = backend,
): Promise<AgentChatDraftMoveReceipt> {
	const parsed = parseAgentChatDraftMoveRequest({
		step: "status",
		transfer: request.transfer,
	});
	if (!parsed || (request.intent !== "finish" && request.intent !== "cancel"))
		throw new Error("The draft recovery request is invalid.");
	const { transfer } = parsed;
	const result = await requestAgentSessionWindowCommand(
		{
			action: "recover_chat_draft",
			transfer,
			intent: request.intent,
			agentId: transfer.target.identity.agentId,
			sourceWindowLabel: transfer.source.windowLabel,
			sourcePaneOwnerId: `${transfer.source.desktopId}:${transfer.source.paneId}`,
		},
		transport,
	);
	if (
		result.kind !== "draft_move" ||
		result.id !== transfer.id ||
		result.digest !== transfer.digest ||
		!["staged", "moved", "committed", "aborted"].includes(result.status)
	)
		throw new Error(
			"The draft recovery receipt is invalid; the outcome is uncertain.",
		);
	return result;
}

/** Every command, as executed against the exact source pane it names. */
export type AgentSessionWindowCommandExecution = {
	agentId: string;
	desktopId: string;
	panelId: string;
} & (
	| Exclude<AgentSessionWindowCommand, AgentSessionPaneChannelStep>
	| (AgentSessionPaneChannelStep & {
			/** The window that sent the step; a `watch` names it as the watcher. */
			replyWindowLabel: string;
	  })
);

/** The source window's copy of a parsed command: the sender's routing fields
 * are replaced by the exact desktop and panel its source pane names. */
function commandExecution(
	payload: CommandPayload,
	source: { desktopId: string; panelId: string },
): AgentSessionWindowCommandExecution {
	const target = {
		agentId: payload.agentId,
		desktopId: source.desktopId,
		panelId: source.panelId,
	};
	switch (payload.action) {
		case "draft_move":
		case "move_chat_pane":
		case "drop_chat_pane":
		case "recover_chat_draft":
			return { ...payload, ...target };
		case "append_draft":
			return {
				action: "append_draft",
				...target,
				target: payload.target,
				owner: payload.owner,
				text: payload.text,
				attachments: payload.attachments,
			};
		case "present_fork":
			return {
				action: "present_fork",
				...target,
				forkedAgentId: payload.forkedAgentId,
			};
		case "set_native_view":
			return { action: "set_native_view", ...target, view: payload.view };
		case "chat_handover":
			return { action: "chat_handover", ...target, step: payload.step };
		case "project_move":
			return { ...target, ...agentSessionProjectMoveStep(payload) };
		case "launch_selection":
		case "chat_pane":
			return {
				...target,
				...agentSessionPaneChannelStep(payload),
				replyWindowLabel: payload.replyWindowLabel,
			};
		case "switch":
			return {
				action: "switch",
				...target,
				targetCredentialId: payload.targetCredentialId,
				...(payload.shareConversations ? { shareConversations: true } : {}),
				...(payload.keepCurrentLogin ? { keepCurrentLogin: true } : {}),
			};
		case "apply_pending":
		case "cancel_pending":
			return { action: payload.action, ...target };
	}
}

/** Installs commands executed by the window that owns the selected pane. */
export function subscribeAgentSessionWindowCommands(
	execute: (
		command: AgentSessionWindowCommandExecution,
	) => Promise<AgentSessionWindowCommandResult>,
	transport: AgentSessionWindowCommandBackend = backend,
	now: () => number = Date.now,
): () => void {
	let disposed = false;
	let stop: (() => void) | undefined;
	void transport
		.listenCommand((candidate) => {
			const payload = parseCommand(candidate);
			if (!payload || payload.expiresAtMs <= now()) return;
			const source = parseLargeViewSourcePaneOwnerId(payload.sourcePaneOwnerId);
			if (!source) return;
			const command = commandExecution(payload, source);
			void execute(command)
				.then(
					(result) =>
						transport.emitResult(payload.replyWindowLabel, {
							generation: payload.generation,
							ok: true,
							result,
						}),
					(error) =>
						transport.emitResult(payload.replyWindowLabel, {
							generation: payload.generation,
							ok: false,
							error: String(error),
							...agentSessionWindowCommandRefusal(error),
						}),
				)
				.catch(() => {});
		})
		.then((unlisten) => {
			if (disposed) unlisten();
			else stop = unlisten;
		})
		.catch(() => {});
	return () => {
		disposed = true;
		stop?.();
	};
}
