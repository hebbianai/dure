import {
	type AgentInputDelivery,
	type AgentInputOutcome,
	agentInputOutcome,
	settleAgentInput,
} from "../../../../cli/lib/contracts/agent-input-delivery.mjs";
import {
	type AgentChatInput,
	parseAgentChatInput,
	type createAgentChatActionRequests,
} from "./agentChatActionRequests";
import { agentChatErrorMessage } from "./agentChatConnectionError";
import type { AgentChatSessionSnapshot } from "./agentChatSessionView";
import { currentProviderExit } from "./agentChatRuntimeRecovery";
import {
	type AgentChatDeliverySubmission,
	type AgentChatSubmission,
	type AgentChatSubmissionStore,
	agentChatSubmissionKey,
	submissionBelongsToRoute,
} from "./agentChatSubmission";
import {
	sameAgentStartTurnIntent,
	type AgentInteractionBindingV1,
} from "./agentConversationContract";
import { t } from "@/lib/i18n";
import type {
	AgentConversationStartTurnV1,
	DureAgentConversationClient,
} from "@/lib/ipc/dureAgentConversation";
import {
	DureBackendRequestError,
	dureBackendRefused,
} from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";

interface SubmissionControllerOptions {
	agentId: string;
	interactionSessionId: string;
	client: DureAgentConversationClient;
	submissionStore: AgentChatSubmissionStore;
	actionRequests: Pick<
		ReturnType<typeof createAgentChatActionRequests>,
		"startTurn" | "steerTurn"
	>;
	getSnapshot: () => AgentChatSessionSnapshot;
	update: (patch: Partial<AgentChatSessionSnapshot>) => void;
	requireConversationAuthority: () => {
		binding: AgentInteractionBindingV1;
		routeAuthority: DureBackendRouteAuthorityV1;
	};
	refresh: () => Promise<void>;
	reconnectAfterActionFailure: (error: unknown) => void;
}

const STEER_UNSUPPORTED = "agent_conversation_steer_unsupported";

function deliveryUnconfirmed(details?: Record<string, unknown>) {
	return new DureBackendRequestError(
		"agent_conversation_turn_unconfirmed",
		t("ipc.agentConversation.deliveryUnconfirmed"),
		{ kind: "operation", disposition: "terminal" },
		details,
	);
}

/** Delivers chat input and owns the receipts it keeps pending, while the
 * session retains authoritative UI state. The composer hands its text to the
 * session, which retains a send it cannot confirm, offered as Retry or Edit,
 * and holds new sends back until that one is settled. */
export class AgentChatSubmissionController {
	private readonly pendingInputs = new Map<
		string,
		{ input: AgentChatSubmission; persisted: boolean }
	>();
	private steerUnsupported = false;
	/** Senders waiting for this session's send in flight to settle. This
	 * controller is the only writer of `sending`. */
	private readonly sendWaiters: (() => void)[] = [];
	constructor(private readonly options: SubmissionControllerOptions) {}
	private get agentId() {
		return this.options.agentId;
	}
	private get interactionSessionId() {
		return this.options.interactionSessionId;
	}
	private get client() {
		return this.options.client;
	}
	private get submissionStore() {
		return this.options.submissionStore;
	}
	private get actionRequests() {
		return this.options.actionRequests;
	}
	private get snapshot() {
		return this.options.getSnapshot();
	}
	private update(patch: Partial<AgentChatSessionSnapshot>) {
		this.options.update(patch);
		if (patch.sending === false)
			for (const wake of this.sendWaiters.splice(0)) wake();
	}
	private requireConversationAuthority() {
		return this.options.requireConversationAuthority();
	}
	private refresh() {
		return this.options.refresh();
	}
	private reconnectAfterActionFailure(error: unknown) {
		this.options.reconnectAfterActionFailure(error);
	}
	get pendingSubmissions(): AgentChatSubmission[] {
		return [...this.pendingInputs.values()].map(({ input }) => input);
	}
	get retryableTurn(): AgentChatDeliverySubmission | undefined {
		return this.pendingSubmissions.find(
			(input): input is AgentChatDeliverySubmission => input.kind !== "edit",
		);
	}

	/** Input for a provider the conversation shows has exited, and no Resume
	 * has relaunched, cannot be delivered or confirmed, so it is refused
	 * before any intent exists; the caller keeps its text. */
	private refuseWhileProviderExited(): void {
		if (currentProviderExit(this.snapshot))
			throw new Error("agent_chat_provider_exited");
	}

	async send(input: string): Promise<void> {
		const parsedInput = parseAgentChatInput(input);
		if (this.snapshot.sending || this.retryableTurn) {
			throw new Error("agent_chat_turn_already_pending");
		}
		await this.deliver("start", parsedInput);
	}

	async queueMessage(input: string): Promise<void> {
		const parsedInput = parseAgentChatInput(input);
		if (this.snapshot.sending)
			throw new Error("agent_chat_turn_already_pending");
		await this.deliver("enqueue", parsedInput);
	}

	/** Queue only an explicit unsupported-channel refusal. Other errors may
	 * follow delivery; surface them instead of creating a second request. */
	async steerOrQueue(input: string): Promise<"steered" | "queued"> {
		const parsedInput = parseAgentChatInput(input);
		const activeTurn = this.snapshot.activeTurn;
		if (!activeTurn || this.steerUnsupported) {
			await this.queueMessage(parsedInput);
			return "queued";
		}
		try {
			const { binding, routeAuthority } = this.requireConversationAuthority();
			await this.client.steerTurn(
				this.actionRequests.steerTurn(binding.runtime, activeTurn, parsedInput),
				routeAuthority,
			);
			void this.refresh();
			return "steered";
		} catch (error) {
			if (dureBackendRefused(error, STEER_UNSUPPORTED)) {
				this.steerUnsupported = true;
				await this.queueMessage(parsedInput);
				return "queued";
			}
			this.reconnectAfterActionFailure(error);
			throw error;
		}
	}

	/** One new turn or queued input, retained until confirmed. */
	private async deliver(
		kind: AgentChatDeliverySubmission["kind"],
		input: AgentChatInput,
	): Promise<void> {
		const turn = this.newTurn(kind, input);
		this.pendingInputs.set(agentChatSubmissionKey(turn), {
			input: turn,
			persisted: false,
		});
		await this.submitTurn(turn);
	}

	private newTurn(
		kind: AgentChatDeliverySubmission["kind"],
		input: AgentChatInput,
	): AgentChatDeliverySubmission {
		this.refuseWhileProviderExited();
		const { binding, routeAuthority } = this.requireConversationAuthority();
		return {
			agentId: this.agentId,
			kind,
			routeAuthority,
			request: this.actionRequests.startTurn(binding.runtime, input),
		};
	}

	/**
	 * Input from a sender outside the pane, such as `dure send`, which keeps
	 * its own text and is told where it landed. Nothing is retained for the
	 * composer's Retry or Edit, and a send retained there does not hold it
	 * back; a send in flight is written first. A new turn while none runs,
	 * the running turn otherwise; input the conversation did not take
	 * because a turn started or ended between that read and the write goes
	 * into its queue, by the rule `dure send` without the app and the
	 * backend's own input follow.
	 */
	async deliverFromSender(input: string): Promise<AgentInputDelivery> {
		const text = parseAgentChatInput(input);
		const { binding, routeAuthority } = this.requireConversationAuthority();
		const activeTurn = this.snapshot.activeTurn;
		let refusal: DureBackendRequestError | undefined;
		const outcomeOf = async (
			delivery: AgentInputDelivery,
			write: () => Promise<unknown>,
		): Promise<AgentInputOutcome> => {
			try {
				await write();
				return { delivery };
			} catch (error) {
				this.reconnectAfterActionFailure(error);
				if (!(error instanceof DureBackendRequestError)) throw error;
				refusal = error;
				return { refused: error.code };
			}
		};
		const writeTurn = (turn: AgentChatDeliverySubmission) =>
			outcomeOf(turn.kind === "start" ? "sent" : "queued", () =>
				this.whileSending(() => this.requestTurn(turn)),
			);
		let direct: AgentConversationStartTurnV1;
		let outcome: AgentInputOutcome;
		if (activeTurn) {
			direct = this.actionRequests.steerTurn(binding.runtime, activeTurn, text);
			// A provider that refused a steer as unsupported is not asked again.
			outcome = this.steerUnsupported
				? { refused: STEER_UNSUPPORTED }
				: await outcomeOf("steered", () =>
						this.client.steerTurn(direct, routeAuthority),
					);
			if ("refused" in outcome && outcome.refused === STEER_UNSUPPORTED)
				this.steerUnsupported = true;
		} else {
			const turn = this.newTurn("start", text);
			direct = turn.request;
			outcome = await writeTurn(turn);
		}
		outcome = await settleAgentInput(outcome, {
			kept: () =>
				this.keptInput(
					direct,
					activeTurn ? null : direct.turnId,
					routeAuthority,
				),
			enqueue: () => writeTurn(this.newTurn("enqueue", text)),
		});
		if ("delivery" in outcome) {
			await this.refresh();
			return outcome.delivery;
		}
		throw "uncertain" in outcome
			? deliveryUnconfirmed()
			: (refusal ?? deliveryUnconfirmed());
	}

	/** What the conversation keeps under `request`'s message ID after a write
	 * it refused, or null for nothing; `turnId` is the turn the request starts
	 * when it starts one. A read that fails leaves the outcome unknown. */
	private async keptInput(
		request: AgentConversationStartTurnV1,
		turnId: string | null,
		routeAuthority: DureBackendRouteAuthorityV1,
	): Promise<AgentInputOutcome | null> {
		const { interactionSessionId, clientMessageId } = request;
		try {
			const kept = await this.client.inspectInput(
				{ schemaVersion: 1, interactionSessionId, clientMessageId },
				routeAuthority,
			);
			return kept && agentInputOutcome(kept, { clientMessageId, turnId });
		} catch (error) {
			this.reconnectAfterActionFailure(error);
			return { uncertain: true };
		}
	}

	/** Writes a sender's new turn or queued input after the send this session
	 * has in flight, if any, holding `sending` meanwhile: the composer's send
	 * goes first, and none starts in the middle of this one. */
	private async whileSending(write: () => Promise<void>): Promise<void> {
		while (this.snapshot.sending)
			await new Promise<void>((wake) => this.sendWaiters.push(wake));
		this.update({ sending: true });
		try {
			await write();
		} finally {
			this.update({ sending: false });
		}
	}

	async dequeueMessage(
		clientMessageId: string,
		restore?: (input: string) => boolean,
	): Promise<string> {
		const { routeAuthority } = this.requireConversationAuthority();
		const request = {
			schemaVersion: 1 as const,
			interactionSessionId: this.interactionSessionId,
			clientMessageId,
		};
		let edit = this.pendingSubmissions.find(
			(input) =>
				input.kind === "edit" &&
				input.request.clientMessageId === clientMessageId,
		);
		if (this.snapshot.sending)
			throw new Error("agent_chat_turn_already_pending");
		this.update({ sending: true, actionError: undefined });
		try {
			if (edit && !submissionBelongsToRoute(edit, routeAuthority))
				throw new Error("agent_chat_queue_edit_backend_changed");
			if (restore) {
				const observed = await this.client.inspectInput(
					request,
					routeAuthority,
				);
				if (
					observed?.kind !== "queued" ||
					(edit && !sameAgentStartTurnIntent(edit.request, observed.intent))
				)
					throw new Error("agent_chat_queue_edit_input_unavailable");
				edit ??= {
					agentId: this.agentId,
					kind: "edit",
					routeAuthority,
					request: observed.intent,
				};
				// Persist the original before cancellation can remove it from the queue.
				await this.submissionStore.put(edit);
				this.pendingInputs.set(agentChatSubmissionKey(edit), {
					input: edit,
					persisted: true,
				});
				this.update({});
			}
			const receipt = await this.client.cancelQueuedTurn(
				request,
				routeAuthority,
			);
			if (edit && !sameAgentStartTurnIntent(edit.request, receipt.intent))
				throw new Error("agent_chat_queue_edit_input_unavailable");
			if (!restore || restore(receipt.intent.input)) {
				if (edit) {
					await this.submissionStore.remove(edit);
					this.pendingInputs.delete(agentChatSubmissionKey(edit));
				}
			}
			return receipt.intent.input;
		} catch (error) {
			this.update({ actionError: agentChatErrorMessage(error) });
			this.reconnectAfterActionFailure(error);
			throw error;
		} finally {
			this.update({ sending: false });
			await this.refresh();
		}
	}

	async retryTurn(): Promise<void> {
		const { routeAuthority } = this.requireConversationAuthority();
		const turn = this.retryableTurn;
		if (!turn || this.snapshot.sending)
			throw new Error("agent_chat_turn_retry_unavailable");
		this.update({ sending: true });
		try {
			if (await this.confirmSubmission(turn, routeAuthority)) {
				this.update({
					sending: false,
					retryTurnAvailable: !!this.retryableTurn,
					actionError: undefined,
				});
				await this.refresh();
				return;
			}
			await this.submitTurn(turn);
		} catch (error) {
			this.update({
				sending: false,
				retryTurnAvailable: !!this.retryableTurn,
				actionError: agentChatErrorMessage(error),
			});
			this.reconnectAfterActionFailure(error);
			throw error;
		}
	}

	async editRetryableTurn(restore: (input: string) => void): Promise<void> {
		if (this.snapshot.sending) return;
		const turn = this.retryableTurn;
		if (!turn) return;
		this.update({ sending: true });
		try {
			// Transfer the text synchronously before retiring its recovery record.
			// A window move can then capture the restored draft during persistence.
			restore(turn.request.input);
			await this.submissionStore.remove(turn);
			this.pendingInputs.delete(agentChatSubmissionKey(turn));
			this.update({
				retryTurnAvailable: !!this.retryableTurn,
				actionError: this.retryableTurn
					? t("ipc.agentConversation.deliveryUnconfirmed")
					: undefined,
			});
		} catch (error) {
			this.update({ actionError: agentChatErrorMessage(error) });
			throw error;
		} finally {
			this.update({ sending: false });
		}
	}

	mergePendingInputs(inputs: AgentChatSubmission[]): void {
		const stored = new Set(inputs.map(agentChatSubmissionKey));
		// Replace persisted projections, retaining originals that never reached storage.
		if (!this.snapshot.sending) {
			for (const [key, entry] of this.pendingInputs)
				if (entry.persisted && !stored.has(key)) this.pendingInputs.delete(key);
		}
		for (const input of inputs)
			this.pendingInputs.set(agentChatSubmissionKey(input), {
				input,
				persisted: true,
			});
		this.update({});
	}

	async confirmSubmission(
		input: AgentChatSubmission,
		authority: DureBackendRouteAuthorityV1,
	): Promise<boolean> {
		if (!submissionBelongsToRoute(input, authority)) return false;
		const observation = await this.client.inspectInput(
			{
				schemaVersion: 1,
				interactionSessionId: input.request.interactionSessionId,
				clientMessageId: input.request.clientMessageId,
			},
			authority,
		);
		if (
			!observation ||
			observation.kind !== (input.kind === "start" ? "turn" : "queued") ||
			!sameAgentStartTurnIntent(input.request, observation.intent) ||
			(observation.kind === "turn" && observation.state !== "accepted") ||
			(input.kind === "edit" && observation.state !== "dispatched")
		)
			return false;
		await this.submissionStore.remove(input);
		this.pendingInputs.delete(agentChatSubmissionKey(input));
		return true;
	}

	/** Asks the backend to take the turn; anything short of that throws. */
	private async requestTurn(turn: AgentChatDeliverySubmission): Promise<void> {
		if (turn.kind === "enqueue") {
			await this.client.enqueueTurn(turn.request, turn.routeAuthority);
			return;
		}
		const state = await this.client.startTurn(
			turn.request,
			turn.routeAuthority,
		);
		if (state !== "accepted") throw deliveryUnconfirmed({ state });
	}

	private async submitTurn(turn: AgentChatDeliverySubmission): Promise<void> {
		this.update({
			sending: true,
			retryTurnAvailable: false,
			actionError: undefined,
		});
		try {
			await this.submissionStore.put(turn);
			this.pendingInputs.set(agentChatSubmissionKey(turn), {
				input: turn,
				persisted: true,
			});
			await this.requestTurn(turn);
			await this.submissionStore.remove(turn);
			this.pendingInputs.delete(agentChatSubmissionKey(turn));
			this.update({ sending: false, retryTurnAvailable: !!this.retryableTurn });
			await this.refresh();
		} catch (error) {
			this.update({
				sending: false,
				retryTurnAvailable: true,
				actionError: agentChatErrorMessage(error),
			});
			this.reconnectAfterActionFailure(error);
			throw error;
		}
	}
}
