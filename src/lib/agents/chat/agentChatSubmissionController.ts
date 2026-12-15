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
import type { AgentChatActiveTurnV1 } from "./agentChatProjection";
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
	type DureBackendInputOriginV1,
	DureBackendRequestError,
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

/** What the session retained of one composer input for Retry or Edit, until
 * it is delivered. A sender outside the pane (`dure send`) keeps its own
 * text and is told where it landed, so nothing is retained for it. */
interface AgentChatRetention {
	turn?: AgentChatDeliverySubmission;
}

/** What the person types and sends at the composer is their own message,
 * and the backend is told so: it lifts a goal pause they caused. Text sent
 * again (a resend of the last message) and a sender's input (`dure send`
 * the app carries) are not the person's new message. */
const TYPED_INPUT_ORIGIN: DureBackendInputOriginV1 = "person";

/** The first write of one input: a new turn or queued input, which carries
 * its origin, or a steer into the running turn from `inputOrigin`. */
type AgentChatInputWrite =
	| { readonly turn: AgentChatDeliverySubmission }
	| {
			readonly steer: AgentChatActiveTurnV1;
			readonly text: AgentChatInput;
			readonly inputOrigin?: DureBackendInputOriginV1;
	  };

function deliveryUnconfirmed(details?: Record<string, unknown>) {
	return new DureBackendRequestError(
		"agent_conversation_turn_unconfirmed",
		t("ipc.agentConversation.deliveryUnconfirmed"),
		{ kind: "operation", disposition: "terminal" },
		details,
	);
}

/** Delivers chat input and owns the receipts it keeps pending, while the
 * session retains authoritative UI state. The composer's input and a
 * sender's follow one rule (`deliver`). The session retains a composer send
 * it cannot confirm, offered as Retry or Edit, and holds new sends back
 * until that one is settled. */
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

	/**
	 * The composer's input: into the running turn while one runs, a new turn
	 * otherwise, and into the conversation's queue at a turn boundary
	 * (`deliver`). A new turn or queued input it cannot confirm is retained,
	 * offered as Retry or Edit. Input it neither delivered nor retained, such
	 * as a steer the conversation refused, goes back through `restore` with
	 * the error, which is also thrown.
	 */
	async send(
		input: string,
		restore?: (input: string, error: unknown) => void,
	): Promise<void> {
		await this.sendFromSession(
			input,
			(text) => this.firstWrite(text, TYPED_INPUT_ORIGIN),
			restore,
		);
	}

	/** Text the session sends again, such as the last message after an
	 * account handoff: delivered and retained as the composer's input is, but
	 * not the person's new message. */
	async resend(input: string): Promise<void> {
		await this.sendFromSession(input, (text) => this.firstWrite(text));
	}

	/** The composer's input for the conversation's queue, behind any turn. */
	async queueMessage(input: string): Promise<void> {
		await this.sendFromSession(input, (text) => ({
			turn: this.newTurn("enqueue", text, TYPED_INPUT_ORIGIN),
		}));
	}

	/** One composer input, delivered while this session holds `sending`. A
	 * send in flight or retained holds it back. */
	private async sendFromSession(
		input: string,
		first: (text: AgentChatInput) => AgentChatInputWrite,
		restore?: (input: string, error: unknown) => void,
	): Promise<void> {
		if (this.snapshot.sending || this.retryableTurn) {
			const error = new Error("agent_chat_turn_already_pending");
			restore?.(input, error);
			throw error;
		}
		this.update({
			sending: true,
			retryTurnAvailable: false,
			actionError: undefined,
		});
		const retention: AgentChatRetention = {};
		try {
			await this.deliver(first(parseAgentChatInput(input)), retention);
		} catch (error) {
			// What this send retained is offered as Retry or Edit while it stays
			// retained; anything else goes back to the composer.
			if (!retention.turn) restore?.(input, error);
			else if (this.pendingInputs.has(agentChatSubmissionKey(retention.turn)))
				this.update({ actionError: agentChatErrorMessage(error) });
			throw error;
		} finally {
			this.update({ sending: false, retryTurnAvailable: !!this.retryableTurn });
		}
		void this.refresh();
	}

	/**
	 * Input from a sender outside the pane, such as `dure send`, which keeps
	 * its own text and is told where it landed. It follows the composer's rule
	 * (`deliver`) after the send this session has in flight, which goes first.
	 * Nothing is retained for the composer's Retry or Edit, and a send
	 * retained there does not hold it back.
	 */
	async deliverFromSender(input: string): Promise<AgentInputDelivery> {
		const text = parseAgentChatInput(input);
		while (this.snapshot.sending)
			await new Promise<void>((wake) => this.sendWaiters.push(wake));
		this.update({ sending: true });
		let delivery: AgentInputDelivery;
		try {
			delivery = await this.deliver(this.firstWrite(text));
		} finally {
			this.update({ sending: false });
		}
		void this.refresh();
		return delivery;
	}

	/** A steer while a turn runs, a new turn otherwise. */
	private firstWrite(
		text: AgentChatInput,
		inputOrigin?: DureBackendInputOriginV1,
	): AgentChatInputWrite {
		const activeTurn = this.snapshot.activeTurn;
		return activeTurn
			? { steer: activeTurn, text, inputOrigin }
			: { turn: this.newTurn("start", text, inputOrigin) };
	}

	private newTurn(
		kind: AgentChatDeliverySubmission["kind"],
		input: AgentChatInput,
		inputOrigin?: DureBackendInputOriginV1,
	): AgentChatDeliverySubmission {
		this.refuseWhileProviderExited();
		const { binding, routeAuthority } = this.requireConversationAuthority();
		return {
			agentId: this.agentId,
			kind,
			routeAuthority,
			request: this.actionRequests.startTurn(binding.runtime, input),
			...(inputOrigin ? { inputOrigin } : {}),
		};
	}

	/**
	 * Delivers one input by the turn-boundary rule
	 * (cli/lib/contracts/agent-input-delivery.mjs), which `dure send` without
	 * the app and the backend's own input follow too. The first write is a
	 * new turn or queued input, or a steer into the running turn. Input the
	 * conversation did not take because a turn started or ended between the
	 * read that chose that write and the write goes into its queue: a new
	 * turn as the same input, under the same IDs, and a steer as a new input,
	 * since a refused steer may be recorded under its ID; every write keeps
	 * the input's origin. With `retention`, the session retains each new turn
	 * or queued input before it is written, until it is delivered; a new
	 * turn's queued copy shares its record. The caller holds `sending` and
	 * refreshes once it is released.
	 */
	private async deliver(
		first: AgentChatInputWrite,
		retention?: AgentChatRetention,
	): Promise<AgentInputDelivery> {
		let refusal: DureBackendRequestError | undefined;
		const retain = async (turn: AgentChatDeliverySubmission) => {
			if (!retention) return;
			retention.turn = turn;
			await this.retain(turn);
		};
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
				this.requestTurn(turn),
			);
		let request: AgentConversationStartTurnV1;
		let route: DureBackendRouteAuthorityV1;
		let written: AgentInputOutcome;
		let enqueue = async () => written;
		if ("turn" in first) {
			const { turn } = first;
			({ request, routeAuthority: route } = turn);
			await retain(turn);
			written = await writeTurn(turn);
			if (turn.kind === "start")
				enqueue = () => writeTurn({ ...turn, kind: "enqueue" });
		} else {
			const { binding, routeAuthority } = this.requireConversationAuthority();
			route = routeAuthority;
			request = this.actionRequests.steerTurn(
				binding.runtime,
				first.steer,
				first.text,
			);
			// A provider that refused a steer as unsupported is not asked again.
			written = this.steerUnsupported
				? { refused: STEER_UNSUPPORTED }
				: await outcomeOf("steered", () =>
						this.client.steerTurn(request, route, first.inputOrigin),
					);
			if ("refused" in written && written.refused === STEER_UNSUPPORTED)
				this.steerUnsupported = true;
			enqueue = async () => {
				const queued = this.newTurn("enqueue", first.text, first.inputOrigin);
				await retain(queued);
				return writeTurn(queued);
			};
		}
		const outcome = await settleAgentInput(written, {
			kept: () =>
				this.keptInput(request, "turn" in first ? request.turnId : null, route),
			enqueue,
		});
		if (!("delivery" in outcome))
			throw "uncertain" in outcome
				? deliveryUnconfirmed()
				: (refusal ?? deliveryUnconfirmed());
		if (retention?.turn) await this.release(retention.turn);
		return outcome.delivery;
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

	/** Keeps a new turn or queued input for Retry or Edit until it is
	 * delivered: in memory first, so a store that fails still leaves it. */
	private async retain(turn: AgentChatDeliverySubmission): Promise<void> {
		const key = agentChatSubmissionKey(turn);
		this.pendingInputs.set(key, { input: turn, persisted: false });
		await this.submissionStore.put(turn);
		this.pendingInputs.set(key, { input: turn, persisted: true });
	}

	private async release(turn: AgentChatDeliverySubmission): Promise<void> {
		await this.submissionStore.remove(turn);
		this.pendingInputs.delete(agentChatSubmissionKey(turn));
	}

	async dequeueMessage(
		clientMessageId: string,
		restore?: (input: string) => boolean,
	): Promise<string> {
		const { routeAuthority } = this.requireConversationAuthority();
		const notice = this.snapshot.queuedMessages.find(
			(input) => input.clientMessageId === clientMessageId,
		)?.notice;
		const request = {
			schemaVersion: 1 as const,
			interactionSessionId: this.interactionSessionId,
			clientMessageId,
			// Dure's notice is withdrawn only while it says what the person
			// saw; one that changed since is read again instead.
			...(notice ? { noticeRevision: notice.revision } : {}),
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

	/** Delivers the retained send again by the same rule, unless the
	 * conversation already took it. */
	async retryTurn(): Promise<void> {
		const { routeAuthority } = this.requireConversationAuthority();
		const turn = this.retryableTurn;
		if (!turn || this.snapshot.sending)
			throw new Error("agent_chat_turn_retry_unavailable");
		this.update({
			sending: true,
			retryTurnAvailable: false,
			actionError: undefined,
		});
		try {
			if (!(await this.confirmSubmission(turn, routeAuthority)))
				await this.deliver({ turn }, {});
		} catch (error) {
			this.update({ actionError: agentChatErrorMessage(error) });
			this.reconnectAfterActionFailure(error);
			throw error;
		} finally {
			this.update({ sending: false, retryTurnAvailable: !!this.retryableTurn });
		}
		void this.refresh();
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
			// A new turn the conversation refused at a turn boundary is queued
			// as the same input.
			(input.kind !== "start" && observation.kind !== "queued") ||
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
			await this.client.enqueueTurn(
				turn.request,
				turn.routeAuthority,
				turn.inputOrigin,
			);
			return;
		}
		const state = await this.client.startTurn(
			turn.request,
			turn.routeAuthority,
			turn.inputOrigin,
		);
		if (state !== "accepted") throw deliveryUnconfirmed({ state });
	}
}
