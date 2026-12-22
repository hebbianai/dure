import { pageWork } from "@/lib/workspace/performance/pageWork";
import { shallow } from "zustand/shallow";
import type { AgentInputDelivery } from "../../../../cli/lib/contracts/agent-input-delivery.mjs";
import { AgentChatSubmissionController } from "./agentChatSubmissionController";
import {
	type AgentChatSessionPort,
	recoverConversationRuntime,
	resumeExitedProvider,
	runtimeUnavailable,
} from "./agentChatRuntimeRecovery";
import {
	createAgentChatActionRequests,
	fingerprintAgentChatAnswer,
} from "@/lib/agents/chat/agentChatActionRequests";
import {
	agentChatErrorMessage,
	shouldReconnectAgentChat,
} from "@/lib/agents/chat/agentChatConnectionError";
import {
	activeAgentChatTurn,
	convergeAgentChatDelta,
	convergeAgentChatHistory,
	convergeAgentChatPage,
} from "@/lib/agents/chat/agentChatProjection";
import {
	type AgentChatRuntimeInvalidationListener,
	AgentChatRuntimeInvalidationRelay,
} from "@/lib/agents/chat/agentChatRuntimeInvalidationRelay";
import { canResendFailedTurn } from "@/lib/agents/chat/failedTurnResend";
import {
	type AgentChatSessionSnapshot,
	settledAgentChatSnapshot,
} from "@/lib/agents/chat/agentChatSessionView";
import type {
	AgentGoalUpdateV1,
	AgentPendingRequestV1,
	AgentTimelinePageV1,
	AgentTimelineReadV1,
} from "@/lib/agents/chat/agentConversationContract";
import { t } from "@/lib/i18n";
import type {
	AgentConversationAnswerPendingV1,
	AgentConversationInterruptTurnV1,
	AgentConversationInvalidationV1,
	AgentConversationSubscriptionV1,
	DureAgentConversationClient,
} from "@/lib/ipc/dureAgentConversation";
import {
	dureBackendAuthorityChanged,
	dureBackendRefused,
} from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { reuseStableRows } from "@/lib/ui/stableRows";
import type {
	AgentChatDeliverySubmission,
	AgentChatSubmission,
	AgentChatSubmissionStore,
} from "./agentChatSubmission";
import { agentChatSubmissionStore } from "./agentChatSubmissionStore";

const TIMELINE_TAIL_ROWS = 128;
const NO_QUEUED_INPUTS: AgentChatSessionSnapshot["queuedMessages"] = [];
type TimerHandle = ReturnType<typeof setTimeout> | number;
type AgentChatReconnectPlan = "backoff" | "reobserve" | "recover_runtime";

interface ConversationEffectLease<Request> {
	request: Request;
	routeAuthority: DureBackendRouteAuthorityV1;
}

interface RetryablePendingAnswer
	extends ConversationEffectLease<AgentConversationAnswerPendingV1> {
	answerFingerprint: string;
}

export interface AgentChatSessionControllerOptions {
	agentId: string;
	interactionSessionId: string;
	client: DureAgentConversationClient;
	submissionStore?: AgentChatSubmissionStore;
	now?: () => number;
	id?: (scope: string) => string;
	setTimer?: (callback: () => void, delayMs: number) => TimerHandle;
	clearTimer?: (timer: TimerHandle) => void;
}

export class AgentChatSessionController {
	private readonly agentId: string;
	private readonly interactionSessionId: string;
	private readonly client: DureAgentConversationClient;
	private readonly submissionStore: AgentChatSubmissionStore;
	private readonly id: (scope: string) => string;
	private readonly actionRequests: ReturnType<
		typeof createAgentChatActionRequests
	>;
	private readonly setTimer: AgentChatSessionControllerOptions["setTimer"];
	private readonly clearTimer: AgentChatSessionControllerOptions["clearTimer"];
	private readonly listeners = new Set<() => void>();
	private readonly runtimeInvalidation =
		new AgentChatRuntimeInvalidationRelay();
	private snapshot: AgentChatSessionSnapshot = {
		phase: "detached",
		reconnecting: false,
		sending: false,
		savingGoal: false,
		retryTurnAvailable: false,
		queuedMessages: [],
		interrupting: false,
		loadingOlder: false,
	};
	private settled = settledAgentChatSnapshot(undefined, this.snapshot);
	private active = false;
	private connectionAttempt = 0;
	private reconnectAttempts = 0;
	private reconnectTimer?: TimerHandle;
	private subscription?: AgentConversationSubscriptionV1;
	private stopSubmissionSubscription?: () => void;
	private routeAuthority?: DureBackendRouteAuthorityV1;
	private refreshRequested = false;
	private refreshing?: Promise<void>;
	private loadingOlder?: Promise<void>;
	private retainExpandedHistory = false;
	private readonly submissions: AgentChatSubmissionController;
	private readonly port: AgentChatSessionPort;
	private get pendingSubmissions(): AgentChatSubmission[] {
		return this.submissions.pendingSubmissions;
	}
	private get retryableTurn(): AgentChatDeliverySubmission | undefined {
		return this.submissions.retryableTurn;
	}
	private readonly retryableAnswers = new Map<string, RetryablePendingAnswer>();
	private retryableInterrupt?: ConversationEffectLease<AgentConversationInterruptTurnV1>;

	constructor(options: AgentChatSessionControllerOptions) {
		this.agentId = options.agentId;
		this.interactionSessionId = options.interactionSessionId;
		this.client = options.client;
		this.submissionStore = options.submissionStore ?? agentChatSubmissionStore;
		this.id = options.id ?? ((scope) => `${scope}-${crypto.randomUUID()}`);
		this.actionRequests = createAgentChatActionRequests({
			interactionSessionId: options.interactionSessionId,
			now: options.now ?? Date.now,
			id: this.id,
		});
		const setTimer = options.setTimer;
		const clearTimer = options.clearTimer;
		this.setTimer = setTimer
			? (callback, delayMs) => setTimer(callback, delayMs)
			: (callback, delayMs) => globalThis.setTimeout(callback, delayMs);
		this.clearTimer = clearTimer
			? (timer) => clearTimer(timer)
			: (timer) => globalThis.clearTimeout(timer);
		this.submissions = new AgentChatSubmissionController({
			agentId: this.agentId,
			interactionSessionId: this.interactionSessionId,
			client: this.client,
			submissionStore: this.submissionStore,
			actionRequests: this.actionRequests,
			getSnapshot: () => this.snapshot,
			update: (patch) => this.update(patch),
			requireConversationAuthority: () => this.requireConversationAuthority(),
			refresh: () => this.refresh(),
			reconnectAfterActionFailure: (error) =>
				this.reconnectAfterActionFailure(error),
		});
		this.port = {
			client: this.client,
			snapshot: this.getSnapshot,
			update: (patch) => this.update(patch),
			authority: () => this.requireConversationAuthority(),
			reobserve: () => this.connect(false),
		};
	}

	async putGoal(update: AgentGoalUpdateV1): Promise<boolean> {
		if (this.snapshot.savingGoal || !this.active || !this.routeAuthority)
			return false;
		const attempt = this.connectionAttempt;
		const authority = this.routeAuthority;
		this.update({ savingGoal: true, goalError: undefined });
		try {
			await this.client.putGoal(
				{
					schemaVersion: 1,
					agentId: this.agentId,
					...update,
					idempotencyKey: this.id("chat-goal"),
					detail: null,
				},
				authority,
			);
			if (!this.active || attempt !== this.connectionAttempt) return false;
			await this.refresh();
			return true;
		} catch (error) {
			if (this.active && attempt === this.connectionAttempt) {
				this.update({
					goalError: dureBackendRefused(error, "agent_goal_conflict")
						? t("agents.goal.conflict")
						: agentChatErrorMessage(error),
				});
				// Reobserve the actual result/conflict; never repeat the write.
				await this.refresh();
			}
			return false;
		} finally {
			this.update({ savingGoal: false });
		}
	}

	getSnapshot = (): AgentChatSessionSnapshot => this.snapshot;
	/** The snapshot without its live text; the same object while only that grows. */
	getSettledSnapshot = () => this.settled;

	subscribe = (listener: () => void): (() => void) => {
		this.listeners.add(listener);
		return () => this.listeners.delete(listener);
	};

	subscribeRuntimeInvalidation = (
		listener: AgentChatRuntimeInvalidationListener,
	): (() => void) => this.runtimeInvalidation.subscribe(listener);

	start(): void {
		if (this.active) return;
		this.active = true;
		this.stopSubmissionSubscription = this.submissionStore.subscribe(() => {
			this.refreshRequested = true;
			if (this.snapshot.phase === "ready" && !this.snapshot.reconnecting)
				void this.refresh();
		});
		void this.connect();
	}

	stop(): void {
		if (!this.active && this.snapshot.phase === "detached") return;
		this.active = false;
		this.stopSubmissionSubscription?.();
		this.stopSubmissionSubscription = undefined;
		this.connectionAttempt += 1;
		this.loadingOlder = undefined;
		this.clearReconnectTimer();
		const subscription = this.subscription;
		this.subscription = undefined;
		if (subscription) void subscription.close().catch(() => {});
		this.update({
			phase: "detached",
			reconnecting: false,
			error: undefined,
			loadingOlder: false,
			olderHistoryError: undefined,
		});
	}

	retryConnection(): void {
		if (!this.active) return;
		this.reconnectAttempts = 0;
		this.clearReconnectTimer();
		void this.connect(true);
	}

	loadOlder(): Promise<void> {
		if (this.loadingOlder) return this.loadingOlder;
		this.requireConversationAuthority();
		const requested = this.snapshot.page;
		if (!requested?.hasMore) return Promise.resolve();
		const cursor = requested.rows[0]?.cursor;
		if (!cursor)
			return Promise.reject(new Error("agent_chat_history_cursor_unavailable"));
		const attempt = this.connectionAttempt;
		this.update({ loadingOlder: true, olderHistoryError: undefined });
		const run = this.loadOlderPage(requested, cursor, attempt);
		const operation = run.finally(() => {
			if (this.loadingOlder !== operation) return;
			this.loadingOlder = undefined;
			this.update({ loadingOlder: false });
		});
		this.loadingOlder = operation;
		return operation;
	}

	private async loadOlderPage(
		requested: AgentTimelinePageV1,
		cursor: AgentTimelinePageV1["finalCursor"],
		attempt: number,
	): Promise<void> {
		try {
			const response = await this.client.read({
				schemaVersion: 1,
				interactionSessionId: this.interactionSessionId,
				direction: "before",
				cursor,
				limit: TIMELINE_TAIL_ROWS,
			});
			if (!this.active || attempt !== this.connectionAttempt) return;
			if (response.read.type === "reset") {
				await this.disconnectAndReconnect(
					new Error("agent_chat_timeline_reset_required"),
				);
				return;
			}
			const current = this.snapshot.page;
			if (!current) throw new Error("agent_chat_page_unavailable");
			const page = convergeAgentChatHistory(
				current,
				requested,
				response.read.page,
				{
					agentId: this.agentId,
					interactionSessionId: this.interactionSessionId,
				},
			);
			this.retainExpandedHistory = true;
			this.applyPage(page, response.routeAuthority);
		} catch (error) {
			if (!this.active || attempt !== this.connectionAttempt) return;
			this.update({ olderHistoryError: agentChatErrorMessage(error) });
			this.reconnectAfterActionFailure(error);
			throw error;
		}
	}

	private async recoverAndConnect(
		binding: AgentTimelinePageV1["binding"],
		routeAuthority: DureBackendRouteAuthorityV1,
	): Promise<void> {
		const attempt = ++this.connectionAttempt;
		this.update({
			phase: "connecting",
			reconnecting: true,
			error: undefined,
		});
		try {
			await recoverConversationRuntime(this.client, binding, routeAuthority);
			if (!this.active || attempt !== this.connectionAttempt) return;
			await this.connect(false);
		} catch (error) {
			if (!this.active || attempt !== this.connectionAttempt) return;
			const reconnect = shouldReconnectAgentChat(error);
			this.update({
				phase: reconnect ? "connecting" : "error",
				reconnecting: reconnect,
				error: agentChatErrorMessage(error),
			});
			if (reconnect) {
				// Recovery is an effect against the inspected binding, not a new
				// authority source. Re-enter inspect on the next attempt so a runtime
				// replacement that completed during backoff can converge directly;
				// if the binding is unchanged, connect will request the same exact
				// recovery again after subscribe proves it is still unavailable.
				this.scheduleReconnect();
			}
		}
	}

	async send(
		input: string,
		restore?: (input: string, error: unknown) => void,
	): Promise<void> {
		await this.submissions.send(input, restore);
	}

	/** The session holds the once-per-failure fence, since every surface of
	 * the window that shows the failure shares it. */
	async resendFailedTurn(): Promise<void> {
		const failure = this.snapshot.page?.latestFailure;
		if (!failure?.userInput || !canResendFailedTurn(this.snapshot))
			throw new Error("agent_chat_failed_turn_resend_unavailable");
		this.update({ resentFailureItemId: failure.itemId });
		await this.submissions.send(failure.userInput, (_input, error) => {
			// Nothing was sent or retained: the failure offers it again.
			this.update({
				resentFailureItemId: undefined,
				actionError: agentChatErrorMessage(error),
			});
		});
	}

	deliverFromSender(input: string): Promise<AgentInputDelivery> {
		return this.submissions.deliverFromSender(input);
	}

	resumeProvider(): Promise<void> {
		return resumeExitedProvider(this.port);
	}

	async queueMessage(input: string): Promise<void> {
		await this.submissions.queueMessage(input);
	}

	dismissActionError(): void {
		if (this.retryableTurn) return;
		this.update({ actionError: undefined });
	}

	async dequeueMessage(
		clientMessageId: string,
		restore?: (input: string) => boolean,
	): Promise<string> {
		return this.submissions.dequeueMessage(clientMessageId, restore);
	}

	readProviderHistory(range: { before: number; after: number }) {
		const { binding, routeAuthority } = this.requireConversationAuthority();
		return this.client.readProviderHistory(binding, range, routeAuthority);
	}

	async loadMoreQueued(): Promise<void> {
		const { routeAuthority } = this.requireConversationAuthority();
		const afterSequence = this.snapshot.queuedMoreAfter;
		if (afterSequence == null || this.snapshot.loadingQueued) return;
		const page = this.snapshot.page;
		this.update({ loadingQueued: true });
		try {
			const next = await this.client.readQueue(
				{
					schemaVersion: 1,
					interactionSessionId: this.interactionSessionId,
					afterSequence,
				},
				routeAuthority,
			);
			if (!this.active || this.snapshot.page !== page) return;
			this.update({
				queuedMessages: [...this.snapshot.queuedMessages, ...next.inputs],
				queuedMoreAfter: next.nextAfter,
			});
		} catch (error) {
			this.update({ actionError: agentChatErrorMessage(error) });
			throw error;
		} finally {
			this.update({ loadingQueued: false });
		}
	}

	async retryTurn(): Promise<void> {
		await this.submissions.retryTurn();
	}

	async editRetryableTurn(restore: (input: string) => void): Promise<void> {
		await this.submissions.editRetryableTurn(restore);
	}

	async answerPending(requestId: string, answer: unknown): Promise<void> {
		const { routeAuthority } = this.requireConversationAuthority();
		if (this.snapshot.answeringRequestId) {
			throw new Error("agent_chat_pending_answer_busy");
		}
		const pending = this.pendingRequest(requestId);
		const fingerprint = fingerprintAgentChatAnswer(answer);
		if (!fingerprint) throw new Error("agent_chat_pending_answer_invalid");
		let retryable = this.retryableAnswers.get(requestId);
		if (retryable && retryable.answerFingerprint !== fingerprint) {
			throw new Error("agent_chat_pending_answer_retry_mismatch");
		}
		if (!retryable) {
			retryable = {
				answerFingerprint: fingerprint,
				routeAuthority,
				request: this.actionRequests.answerPending(pending, answer),
			};
			this.retryableAnswers.set(requestId, retryable);
		}
		this.update({ answeringRequestId: requestId, actionError: undefined });
		try {
			await this.client.answerPending(
				retryable.request,
				retryable.routeAuthority,
			);
			this.retryableAnswers.delete(requestId);
			this.update({ answeringRequestId: undefined });
			void this.refresh();
		} catch (error) {
			this.update({
				answeringRequestId: undefined,
				actionError: agentChatErrorMessage(error),
			});
			this.reconnectAfterActionFailure(error);
			throw error;
		}
	}

	async interrupt(): Promise<void> {
		if (this.snapshot.interrupting) {
			throw new Error("agent_chat_interrupt_busy");
		}
		const activeTurn = this.snapshot.activeTurn;
		if (!activeTurn) throw new Error("agent_chat_interrupt_unavailable");
		const { binding, routeAuthority } = this.requireConversationAuthority();
		this.retryableInterrupt ??= {
			routeAuthority,
			request: this.actionRequests.interruptTurn(binding.runtime, activeTurn),
		};
		this.update({ interrupting: true, actionError: undefined });
		try {
			await this.client.interruptTurn(
				this.retryableInterrupt.request,
				this.retryableInterrupt.routeAuthority,
			);
			this.retryableInterrupt = undefined;
			this.update({ interrupting: false });
			void this.refresh();
		} catch (error) {
			this.update({
				interrupting: false,
				actionError: agentChatErrorMessage(error),
			});
			this.reconnectAfterActionFailure(error);
			throw error;
		}
	}

	/** Tells the views only what changed: every step of a read reports here, and
	 * a streamed word that one step applied is no news to the others. */
	private update(patch: Partial<AgentChatSessionSnapshot>): void {
		const next: AgentChatSessionSnapshot = {
			...this.snapshot,
			...patch,
			pendingQueueEdits: reuseStableRows(
				this.snapshot.pendingQueueEdits,
				this.pendingSubmissions
					.filter((input) => input.kind === "edit")
					.map((input) => ({
						clientMessageId: input.request.clientMessageId,
						preview: input.request.input.slice(0, 512),
					})),
			),
		};
		if (shallow(this.snapshot, next)) return;
		this.snapshot = next;
		this.settled = settledAgentChatSnapshot(this.settled, next);
		for (const listener of this.listeners) listener();
	}
	private requireConversationAuthority() {
		const binding = this.snapshot.page?.binding;
		const routeAuthority = this.routeAuthority;
		if (!binding || !routeAuthority || this.snapshot.phase !== "ready") {
			throw new Error("agent_chat_binding_unavailable");
		}
		return { binding, routeAuthority };
	}

	private pendingRequest(requestId: string): AgentPendingRequestV1 {
		const pending = this.snapshot.page?.pendingRequests.find(
			(candidate) => candidate.request.requestId === requestId,
		);
		if (!pending) throw new Error("agent_chat_pending_request_unavailable");
		return pending;
	}
	private reconnectAfterActionFailure(error: unknown): void {
		if (runtimeUnavailable(error))
			void this.disconnectAndReconnect(error, "recover_runtime");
		else if (dureBackendAuthorityChanged(error))
			void this.disconnectAndReconnect(error, "reobserve");
	}

	private async connect(allowRecovery = true): Promise<void> {
		if (!this.active) return;
		const attempt = ++this.connectionAttempt;
		this.loadingOlder = undefined;
		this.clearReconnectTimer();
		this.update({
			phase:
				this.snapshot.page && this.snapshot.phase !== "connecting"
					? "ready"
					: "connecting",
			reconnecting: !!this.snapshot.page,
			error: undefined,
			loadingOlder: false,
			olderHistoryError: undefined,
		});
		let opened: AgentConversationSubscriptionV1 | undefined;
		let inspected:
			| {
					binding: AgentTimelinePageV1["binding"];
					routeAuthority: DureBackendRouteAuthorityV1;
			  }
			| undefined;
		try {
			const inspection = await this.client.inspect(this.agentId);
			if (
				!inspection.binding ||
				inspection.binding.interactionSessionId !== this.interactionSessionId
			) {
				throw new Error("agent_chat_binding_unavailable");
			}
			inspected = {
				binding: inspection.binding,
				routeAuthority: inspection.routeAuthority,
			};
			if (!this.active || attempt !== this.connectionAttempt) return;
			opened = await this.client.subscribe(
				{
					schemaVersion: 1,
					interactionSessionId: this.interactionSessionId,
					direction: "tail",
					cursor: null,
					limit: 128,
				},
				(event) => this.onInvalidation(event),
			);
			if (!this.active || attempt !== this.connectionAttempt) {
				await opened.close();
				return;
			}
			const inputs = await this.submissionStore.list(
				this.agentId,
				this.interactionSessionId,
			);
			if (!this.active || attempt !== this.connectionAttempt) {
				await opened.close();
				return;
			}
			// Preserve the originating backend authority even if this profile is retargeted.
			this.submissions.mergePendingInputs(inputs);
			for (const input of this.pendingSubmissions) {
				await this.submissions.confirmSubmission(input, opened.routeAuthority);
			}
			if (!this.active || attempt !== this.connectionAttempt) {
				await opened.close();
				return;
			}
			this.applyRead(opened.initial, opened.routeAuthority);
			const previous = this.subscription;
			this.subscription = opened;
			opened = undefined;
			if (previous) void previous.close().catch(() => {});
			this.reconnectAttempts = 0;
			this.update({
				phase: "ready",
				retryTurnAvailable: !!this.retryableTurn,
				reconnecting: false,
				error: undefined,
				actionError: this.retryableTurn
					? (this.snapshot.actionError ??
						t("ipc.agentConversation.deliveryUnconfirmed"))
					: this.retryableAnswers.size > 0 || this.retryableInterrupt
						? this.snapshot.actionError
						: undefined,
			});
			if (this.refreshRequested) void this.refresh();
		} catch (error) {
			if (opened) void opened.close().catch(() => {});
			if (!this.active || attempt !== this.connectionAttempt) return;
			this.invalidateObservedRuntime();
			const recovery =
				inspected && runtimeUnavailable(error) ? inspected : undefined;
			if (recovery && allowRecovery) {
				await this.recoverAndConnect(recovery.binding, recovery.routeAuthority);
				return;
			}
			const recoveryRequired = !!recovery;
			const reconnect = shouldReconnectAgentChat(error);
			this.update({
				phase: !reconnect
					? "error"
					: recoveryRequired
						? "connecting"
						: !this.snapshot.page
							? "error"
							: this.snapshot.phase === "connecting"
								? "connecting"
								: "ready",
				reconnecting: reconnect,
				error: agentChatErrorMessage(error),
			});
			if (reconnect) this.scheduleReconnect();
		}
	}

	private applyRead(
		read: AgentTimelineReadV1,
		routeAuthority: DureBackendRouteAuthorityV1,
	): void {
		if (read.type === "reset") {
			throw new Error("agent_chat_timeline_reset_required");
		}
		const page = convergeAgentChatPage(this.snapshot.page, read.page, {
			agentId: this.agentId,
			interactionSessionId: this.interactionSessionId,
		});
		this.applyPage(page, routeAuthority);
		if (page === read.page) this.retainExpandedHistory = false;
	}

	private applyPage(
		page: AgentTimelinePageV1,
		routeAuthority: DureBackendRouteAuthorityV1,
	): void {
		this.routeAuthority = routeAuthority;
		const runtimeGeneration = {
			routeAuthority,
			bindingRevision: page.binding.bindingRevision,
			runtimeGeneration: page.binding.runtime.runtimeGeneration,
			providerEpoch: page.binding.runtime.providerEpoch,
		};
		this.runtimeInvalidation.observe(runtimeGeneration);
		for (const requestId of this.retryableAnswers.keys()) {
			if (
				!page.pendingRequests.some(
					(pending) => pending.request.requestId === requestId,
				)
			) {
				this.retryableAnswers.delete(requestId);
			}
		}
		const activeTurn = activeAgentChatTurn(page);
		if (
			this.retryableInterrupt &&
			activeTurn?.turnId !== this.retryableInterrupt.request.turnId
		) {
			this.retryableInterrupt = undefined;
		}
		this.update({
			page,
			activeTurn,
			queuedMessages: page.queuedInputs?.inputs ?? NO_QUEUED_INPUTS,
			queuedMoreAfter: page.queuedInputs?.nextAfter ?? null,
			retryTurnAvailable: !!this.retryableTurn,
		});
	}

	private onInvalidation(event: AgentConversationInvalidationV1): void {
		pageWork.counts["event.chat"]++;
		if (!this.active) return;
		if (event.kind === "error") {
			void this.disconnectAndReconnect(
				event.error,
				runtimeUnavailable(event.error) ? "reobserve" : "backoff",
			);
			return;
		}
		if (event.kind === "changed" && event.kinds.includes("runtime")) {
			void this.disconnectAndReconnect(
				new Error("agent_conversation_runtime_unavailable"),
				"reobserve",
			);
			return;
		}
		if (event.kind === "reset_required" && event.backendReplaced) {
			void this.disconnectAndReconnect(
				new Error("agent_chat_backend_replaced"),
				"reobserve",
			);
			return;
		}
		void this.refresh();
	}

	private invalidateObservedRuntime(): void {
		this.runtimeInvalidation.invalidate();
		// An active turn is a projection of the observed runtime, not durable
		// timeline history. A successful reobserve may project it again.
		this.update({ activeTurn: undefined });
	}

	private refresh(): Promise<void> {
		this.refreshRequested = true;
		if (this.refreshing) return this.refreshing;
		this.refreshing = (async () => {
			const attempt = this.connectionAttempt;
			try {
				// Batch invalidations delivered in the same WebView task. An event
				// arriving after the read starts still schedules one follow-up read.
				await Promise.resolve();
				while (this.active && this.refreshRequested) {
					this.refreshRequested = false;
					const inputs = await this.submissionStore.list(
						this.agentId,
						this.interactionSessionId,
					);
					if (!this.active || attempt !== this.connectionAttempt) return;
					this.submissions.mergePendingInputs(inputs);
					let page = this.snapshot.page;
					if (!page || !this.routeAuthority) {
						throw new Error("agent_chat_page_unavailable");
					}
					let moreNewerRows: boolean;
					do {
						const cursor = page.finalCursor;
						const response = await this.client.read({
							schemaVersion: 1,
							interactionSessionId: this.interactionSessionId,
							direction: "after",
							cursor,
							limit: TIMELINE_TAIL_ROWS,
						});
						if (!this.active || attempt !== this.connectionAttempt) return;
						if (response.read.type === "reset") {
							throw new Error("agent_chat_timeline_reset_required");
						}
						moreNewerRows = response.read.page.hasMore;
						const latest = this.snapshot.page;
						if (
							!latest ||
							latest.finalCursor.epoch !== cursor.epoch ||
							latest.finalCursor.sequence !== cursor.sequence
						) {
							throw new Error("agent_chat_delta_base_changed");
						}
						page = convergeAgentChatDelta(
							latest,
							response.read.page,
							{
								agentId: this.agentId,
								interactionSessionId: this.interactionSessionId,
							},
							this.loadingOlder || this.retainExpandedHistory
								? undefined
								: TIMELINE_TAIL_ROWS,
						);
						this.applyPage(page, response.routeAuthority);
						if (moreNewerRows && page.finalCursor.sequence <= cursor.sequence) {
							throw new Error("agent_chat_delta_cursor_stalled");
						}
					} while (this.active && moreNewerRows);
					if (!this.snapshot.sending) {
						for (const input of this.pendingSubmissions) {
							await this.submissions.confirmSubmission(
								input,
								this.routeAuthority,
							);
						}
						if (!this.active || attempt !== this.connectionAttempt) return;
						this.update({
							retryTurnAvailable: !!this.retryableTurn,
							actionError: this.retryableTurn
								? (this.snapshot.actionError ??
									t("ipc.agentConversation.deliveryUnconfirmed"))
								: this.snapshot.retryTurnAvailable
									? undefined
									: this.snapshot.actionError,
						});
					}
				}
			} catch (error) {
				if (this.active && attempt === this.connectionAttempt) {
					await this.disconnectAndReconnect(error);
				}
			} finally {
				this.refreshing = undefined;
				if (this.active && this.refreshRequested) void this.refresh();
			}
		})();
		return this.refreshing;
	}

	private async disconnectAndReconnect(
		error: unknown,
		plan: AgentChatReconnectPlan = "backoff",
	): Promise<void> {
		const recovery =
			plan === "recover_runtime" && this.snapshot.page && this.routeAuthority
				? {
						binding: this.snapshot.page.binding,
						routeAuthority: this.routeAuthority,
					}
				: undefined;
		this.invalidateObservedRuntime();
		const attempt = ++this.connectionAttempt;
		this.loadingOlder = undefined;
		const subscription = this.subscription;
		this.subscription = undefined;
		if (subscription) await subscription.close().catch(() => {});
		if (!this.active || attempt !== this.connectionAttempt) return;
		this.update({
			phase:
				plan !== "backoff"
					? "connecting"
					: this.snapshot.page
						? "ready"
						: "error",
			reconnecting: true,
			error: agentChatErrorMessage(error),
			loadingOlder: false,
			olderHistoryError: undefined,
		});
		if (recovery) {
			await this.recoverAndConnect(recovery.binding, recovery.routeAuthority);
		} else if (plan !== "backoff") {
			void this.connect(true);
		} else {
			this.scheduleReconnect();
		}
	}

	private scheduleReconnect(reconnect = () => void this.connect()): void {
		if (!this.active || this.reconnectTimer) return;
		// A pane never gives up on its agent. A runtime replacement (model or
		// credential switch) legitimately outlives any fixed attempt budget —
		// a cold provider relay can take longer to boot than a whole backoff
		// ladder — and a session that stops retrying strands a live
		// conversation behind a stale page until the pane is reopened. The
		// DELAY is bounded; the attempts are not.
		const delay = Math.min(
			250 * 2 ** Math.min(this.reconnectAttempts, 4),
			4_000,
		);
		this.reconnectAttempts += 1;
		this.reconnectTimer = this.setTimer?.(() => {
			this.reconnectTimer = undefined;
			reconnect();
		}, delay);
	}

	private clearReconnectTimer(): void {
		if (this.reconnectTimer) this.clearTimer?.(this.reconnectTimer);
		this.reconnectTimer = undefined;
	}
}
