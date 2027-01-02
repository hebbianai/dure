import {
	type AgentInputDelivery,
	type AgentInputOutcome,
	agentInputOutcome,
	DELIVERED,
	settleAgentInput,
} from "../../../../cli/lib/contracts/agent-input-delivery.mjs";
import {
	type AgentChatInput,
	type ResendIds,
	parseAgentChatInput,
	type createAgentChatActionRequests,
} from "./agentChatActionRequests";
import { agentChatErrorMessage, cloudInputRefusal } from "./agentChatConnectionError";
import type {
	AgentChatSessionSnapshot,
	RestoreRetainedInput,
	RestoreUnsentInput,
} from "./agentChatSessionView";
import {
	type AgentChatDeliverySubmission,
	type AgentChatSubmission,
	type AgentChatSubmissionStore,
	agentChatSubmissionKey,
	submissionBelongsToRoute,
} from "./agentChatSubmission";
import { isResendId } from "./unconfirmedResend";
import { editedInputIdScope } from "./workMessageDraft";
import {
	sameAgentStartTurnIntent,
	type AgentInteractionBindingV1,
} from "./agentConversationContract";
import { t } from "@/lib/i18n";
import {
	type AgentConversationStartTurnV1,
	type AgentInputDeliveryV1,
	DELIVER_INPUT_CAPABILITY,
	type DureAgentConversationClient,
	requeuedInputId,
} from "@/lib/ipc/dureAgentConversation";
import {
	type DureBackendInputOriginV1,
	DureBackendRequestError,
	dureBackendCapabilityMissing,
	dureBackendRefused,
	dureBackendRefusedForGood,
} from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { privateRefusal } from "@/lib/work/privateDetails";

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

/** For a backend without `deliver_input`. It goes in 0.4.0. */
const STEER_UNSUPPORTED = "agent_conversation_steer_unsupported";

/** `deliver_input`'s refusal of input for a conversation that takes none now,
 * such as that of a Chat its person stopped. Nothing was sent. */
export const RUNTIME_UNAVAILABLE = "agent_conversation_runtime_unavailable";

/** How long a start for queued input reads as running, with Resume inactive,
 * when nothing else is heard of it. */
export const START_NOTE_MS = 60_000;

/** What the session retained of one composer input for Retry or Edit, until
 * it is delivered. A sender outside the pane (`dure send`) keeps its own
 * text and is told where it landed, so nothing is retained for it. */
interface AgentChatRetention {
	turn?: AgentChatDeliverySubmission;
}

/** What the person types and sends at the composer is their own message,
 * and the backend is told so: it lifts a goal pause they caused. A sender's
 * input (`dure send` the app carries) is not the person's new message. */
const TYPED_INPUT_ORIGIN: DureBackendInputOriginV1 = "person";

/** A Retry, and what it does when the backend answers unconfirmed again:
 * leave the input under its IDs, or send its text as a new message. */
type AgentChatRetry = "same_ids" | "new_message";

/** What a look-up found the conversation keeps of a retained send. */
interface AgentChatKept {
	/** A turn that ended without its provider's confirmation: failed, or
	 * left uncertain. */
	ended?: boolean;
}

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
	private listedInputs: AgentChatSubmission[] = [];
	/** A read ended while an input was being sent, so it confirmed none. The
	 * backend may have taken that input with only its answer lost, and no
	 * later event has to say so: a failed send asks once more for its own. */
	confirmationOwed = false;
	private readonly pendingInputs = new Map<
		string,
		{ input: AgentChatSubmission; persisted: boolean }
	>();
	/** For a backend without `deliver_input`. It goes in 0.4.0. */
	private steerUnsupported = false;
	/** Senders waiting for this session's send in flight to settle. This
	 * controller is the only writer of `sending`. */
	private readonly sendWaiters: (() => void)[] = [];
	/** The kept send last returned to the draft for a provider's exit with
	 * nobody asking, and that exit (`editRetryableTurn`). */
	private returnedUnasked?: string;
	/** The refused send whose words a draft took back last, whether or not
	 * its record could be retired. */
	private returnedRefused?: string;
	private startNoteEnds?: ReturnType<typeof setTimeout>;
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
	/** Local edits whose original input has not yet reached its draft. */
	get pendingQueueEdits(): NonNullable<
		AgentChatSessionSnapshot["pendingQueueEdits"]
	> {
		return this.pendingSubmissions
			.filter((input) => input.kind === "edit")
			.map((input) => ({
				clientMessageId: input.request.clientMessageId,
				preview: input.request.input.slice(0, 512),
			}));
	}
	get retryableTurn(): AgentChatDeliverySubmission | undefined {
		return this.pendingSubmissions.find(
			(input): input is AgentChatDeliverySubmission => input.kind !== "edit",
		);
	}

	/**
	 * The composer's input, where the backend says (`deliver`), also for a
	 * Chat that ended: the backend starts it for the input, or refuses. Input
	 * it cannot confirm stays retained, offered as Retry or Edit. Input it
	 * neither delivered nor retained goes back through `restore` with the
	 * error, which is also thrown. So does input the backend refused, as for a
	 * Chat its person stopped; where `restore` answers false, as for a
	 * composer that is gone, it stays retained. A Work edit names the
	 * original input. A resend supplies the same IDs on both devices.
	 */
	async send(
		input: string,
		restore?: RestoreUnsentInput,
		identity?: string | ResendIds,
	): Promise<void> {
		await this.sendFromSession(
			input,
			(text) => this.newTurn("start", text, TYPED_INPUT_ORIGIN, identity),
			restore,
		);
	}

	/** The composer's input for the conversation's queue, behind any turn. */
	async queueMessage(input: string): Promise<void> {
		await this.sendFromSession(input, (text) =>
			this.newTurn("enqueue", text, TYPED_INPUT_ORIGIN),
		);
	}

	/** One composer input, delivered while this session holds `sending`. A
	 * send in flight or retained holds it back. */
	private async sendFromSession(
		input: string,
		first: (text: AgentChatInput) => AgentChatDeliverySubmission,
		restore?: RestoreUnsentInput,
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
			inputRefusedFor: undefined,
		});
		const retention: AgentChatRetention = {};
		let confirm = false;
		try {
			await this.deliver(first(parseAgentChatInput(input)), retention);
		} catch (error) {
			const { turn } = retention;
			const refused = dureBackendRefused(error, RUNTIME_UNAVAILABLE);
			const cloud = cloudInputRefusal(error, this.snapshot.page);
			const checked = privateRefusal(error);
			if (turn && refused)
				this.update({
					inputRefusedFor: turn.request.runtime,
					startingForInput: false,
				});
			// What this send retained is offered as Retry or Edit while it stays
			// retained; anything else goes back to the composer. Refused, nothing
			// was sent: the composer takes its text back too, and only then does
			// the record of it go.
			const rejected = turn && isResendId(turn.request.clientMessageId) && (
				dureBackendCapabilityMissing(error, DELIVER_INPUT_CAPABILITY) ||
				(dureBackendRefused(error, "agent_conversation_provider_failed") && dureBackendRefusedForGood(error))
			);
			if (!turn) restore?.(input, error);
			else if (checked && !restore) {
				// Nobody here takes it back, and its sender keeps its own words.
				// Retained, it would be refused again under its ID for good.
				await this.release(turn);
			} else if (
				(refused || cloud || rejected || checked) &&
				restore &&
				(checked
					? restore(input, error, turn.request.clientMessageId)
					: restore(input, error)) !== false
			) {
				this.returnedRefused = agentChatSubmissionKey(turn);
				await this.release(turn);
			} else if (this.pendingInputs.has(agentChatSubmissionKey(turn))) {
				confirm = this.confirmationOwed;
				this.update({ actionError: cloud ?? agentChatErrorMessage(error) });
			}
			throw error;
		} finally {
			this.update({ sending: false, retryTurnAvailable: !!this.retryableTurn });
			if (confirm) void this.refresh();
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
			delivery = await this.deliver(this.newTurn("start", text));
		} finally {
			this.update({ sending: false });
		}
		void this.refresh();
		return delivery;
	}

	private newTurn(
		kind: AgentChatDeliverySubmission["kind"],
		input: AgentChatInput,
		inputOrigin?: DureBackendInputOriginV1,
		identity?: string | ResendIds,
	): AgentChatDeliverySubmission {
		const { binding, routeAuthority } = this.requireConversationAuthority();
		return {
			agentId: this.agentId,
			kind,
			routeAuthority,
			request: this.actionRequests.startTurn(
				binding.runtime,
				input,
				typeof identity === "string" ? editedInputIdScope(identity) : identity,
			),
			...(inputOrigin ? { inputOrigin } : {}),
		};
	}

	/**
	 * Delivers one input where the backend says (`deliver_input`): the
	 * running turn, a new one or the queue. With `retention` the session
	 * retains it before it is written, until it is delivered, and Retry asks
	 * again under the same IDs (`again`). A turn that had ended without its
	 * provider's confirmation before Retry asked, and that the backend still
	 * answers as unconfirmed, gets that answer under those IDs for good: its
	 * text goes as a new message (#4301). Input meant for the queue, and
	 * every input to a backend without the operation, goes by the client's
	 * own rule, which goes in 0.4.0.
	 */
	private async deliver(
		turn: AgentChatDeliverySubmission,
		retention?: AgentChatRetention,
		again?: AgentChatRetry,
	): Promise<AgentInputDelivery> {
		if (turn.kind === "enqueue")
			return this.deliverToOlderBackend(turn, retention, !!again);
		if (retention) {
			retention.turn = turn;
			await this.retain(turn);
		}
		let delivery: AgentInputDeliveryV1;
		try {
			delivery = await this.client.deliverInput(
				turn.request,
				turn.routeAuthority,
				turn.inputOrigin,
			);
		} catch (error) {
			if (!dureBackendCapabilityMissing(error, DELIVER_INPUT_CAPABILITY)) {
				this.reconnectAfterActionFailure(error);
				throw error;
			}
			// The legacy steer and queue path assigns fresh IDs. It cannot
			// safely deliver a press shared with another device.
			if (isResendId(turn.request.clientMessageId)) throw error;
			// Nothing was sent: the backend predates the operation.
			return this.deliverToOlderBackend(turn, retention, !!again);
		}
		// Withdrawn: it was queued, and the person took it back. Any other
		// word is not confirmed, and the input stays offered as Retry.
		const delivered = delivery === "withdrawn" ? "queued" : DELIVERED[delivery];
		if (!delivered) {
			if (again === "new_message")
				return this.deliver(await this.asNewMessage(turn), retention);
			throw deliveryUnconfirmed({ delivery });
		}
		if (delivery === "relaunching") this.startsForInput();
		if (retention) await this.release(turn);
		return delivered;
	}

	/**
	 * Delivers one input by the turn-boundary rule
	 * (cli/lib/contracts/agent-input-delivery.mjs), which `dure send` without
	 * the app follows too for a backend without `deliver_input`.
	 * It goes in 0.4.0, but for input meant for the queue. The first write is a
	 * new turn or queued input, or, for a new input while a turn runs, a steer,
	 * which is not retained. Input the
	 * conversation did not take because a turn started or ended between the
	 * read that chose that write and the write goes into its queue: a new
	 * turn as the same input, under the same IDs, and a steer as a new input,
	 * since a refused steer may be recorded under its ID; every write keeps
	 * the input's origin. With `retention`, the session retains each new turn
	 * or queued input before it is written, until it is delivered; a new
	 * turn's queued copy shares its record. The caller holds `sending` and
	 * refreshes once it is released.
	 */
	private async deliverToOlderBackend(
		turn: AgentChatDeliverySubmission,
		retention: AgentChatRetention | undefined,
		again: boolean,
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
		const steer =
			again || turn.kind !== "start" ? null : this.snapshot.activeTurn;
		if (!steer) {
			({ request, routeAuthority: route } = turn);
			await retain(turn);
			written = await writeTurn(turn);
			if (turn.kind === "start")
				enqueue = () => writeTurn({ ...turn, kind: "enqueue" });
		} else {
			if (retention?.turn) {
				await this.release(turn);
				retention.turn = undefined;
			}
			const text = turn.request.input as AgentChatInput;
			const { binding, routeAuthority } = this.requireConversationAuthority();
			route = routeAuthority;
			request = this.actionRequests.steerTurn(binding.runtime, steer, text);
			// A provider that refused a steer as unsupported is not asked again.
			written = this.steerUnsupported
				? { refused: STEER_UNSUPPORTED }
				: await outcomeOf("steered", () =>
						this.client.steerTurn(request, route, turn.inputOrigin),
					);
			if ("refused" in written && written.refused === STEER_UNSUPPORTED)
				this.steerUnsupported = true;
			enqueue = async () => {
				const queued = this.newTurn("enqueue", text, turn.inputOrigin);
				await retain(queued);
				return writeTurn(queued);
			};
		}
		const outcome = await settleAgentInput(written, {
			kept: () => this.keptInput(request, steer ? null : request.turnId, route),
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
	 * when it starts one. A read that fails leaves the outcome unknown. For a
	 * backend without `deliver_input`. It goes in 0.4.0. */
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

	/** Notes that the backend starts the provider for queued input. It can go
	 * on trying without saying why it can't, so the note ends by itself. */
	private startsForInput(): void {
		clearTimeout(this.startNoteEnds);
		this.update({ startingForInput: true });
		this.startNoteEnds = setTimeout(
			() => this.update({ startingForInput: false }),
			START_NOTE_MS,
		);
	}

	/** Keeps a new turn or queued input for Retry or Edit until it is
	 * delivered: in memory first, so a store that fails still leaves it. */
	private async retain(turn: AgentChatDeliverySubmission): Promise<void> {
		const key = agentChatSubmissionKey(turn);
		this.pendingInputs.set(key, { input: turn, persisted: false });
		await this.submissionStore.put(turn);
		this.pendingInputs.set(key, { input: turn, persisted: true });
	}

	private async release(turn: AgentChatSubmission): Promise<void> {
		await this.submissionStore.remove(turn);
		this.pendingInputs.delete(agentChatSubmissionKey(turn));
	}

	/** `turn`'s text as a new message, retained in its place. If the swap
	 * fails, the old send alone stays retained. */
	private async asNewMessage(
		turn: AgentChatDeliverySubmission,
	): Promise<AgentChatDeliverySubmission> {
		const fresh = this.newTurn(
			turn.kind,
			parseAgentChatInput(turn.request.input),
			turn.inputOrigin,
			turn.request.clientMessageId,
		);
		try {
			await this.retain(fresh);
			await this.release(turn);
		} catch (error) {
			this.pendingInputs.delete(agentChatSubmissionKey(fresh));
			await this.submissionStore.remove(fresh).catch(() => undefined);
			throw error;
		}
		return fresh;
	}

	/** Return the original, even if this window already took it out for
	 * editing. The queue only carries a preview. Reading never cancels it. */
	async readQueuedMessage(clientMessageId: string): Promise<string> {
		const { routeAuthority } = this.requireConversationAuthority();
		const edit = this.pendingEdit(clientMessageId);
		if (edit) {
			if (!submissionBelongsToRoute(edit, routeAuthority))
				throw new Error("agent_chat_queue_edit_backend_changed");
			return edit.request.input;
		}
		return (await this.queuedIntent(clientMessageId, routeAuthority)).input;
	}

	private pendingEdit(clientMessageId: string) {
		return this.pendingSubmissions.find(
			(input) => input.kind === "edit" && input.request.clientMessageId === clientMessageId,
		);
	}

	private async queuedIntent(clientMessageId: string, routeAuthority: DureBackendRouteAuthorityV1) {
		const observed = await this.client.inspectInput(
			{ schemaVersion: 1, interactionSessionId: this.interactionSessionId, clientMessageId },
			routeAuthority,
		);
		if (observed?.kind !== "queued")
			throw new Error("agent_chat_queue_edit_input_unavailable");
		return observed.intent;
	}

	async dequeueMessage(
		clientMessageId: string,
		restore?: (input: string) => boolean,
	): Promise<string> {
		const { routeAuthority } = this.requireConversationAuthority();
		const notice = this.snapshot.queuedMessages.find(
			(input) => input.clientMessageId === clientMessageId,
		)?.notice;
		const input = {
			schemaVersion: 1 as const,
			interactionSessionId: this.interactionSessionId,
			clientMessageId,
		};
		const request = {
			...input,
			// Dure's notice is withdrawn only while it says what the person
			// saw; one that changed since is read again instead.
			...(notice ? { noticeRevision: notice.revision } : {}),
		};
		let edit = this.pendingEdit(clientMessageId);
		if (this.snapshot.sending)
			throw new Error("agent_chat_turn_already_pending");
		this.update({ sending: true, actionError: undefined });
		try {
			if (edit && !submissionBelongsToRoute(edit, routeAuthority))
				throw new Error("agent_chat_queue_edit_backend_changed");
			// A lost cancellation reply leaves the original edit here. On retry,
			// inspection may already show the turn. Check the cancel receipt below.
			if (restore && !edit) {
				edit = {
					agentId: this.agentId,
					kind: "edit",
					routeAuthority,
					request: await this.queuedIntent(clientMessageId, routeAuthority),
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
			// Cancellation removes the queue entry even when the provider
			// may have taken it. Only inspection exposes that attempt.
			const kept = await this.client.inspectInput(input, routeAuthority).catch(() => null);
			if (kept?.kind !== "queued")
				this.update({ actionError: t("ipc.agentConversation.deliveryUnconfirmed") });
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
	 * conversation already took it. A turn that had ended without its
	 * provider's confirmation goes again as a new message (`deliver`): the
	 * person was told to check the conversation first. What the conversation
	 * kept is read before the backend is asked, so a turn that ends while
	 * Retry runs keeps its IDs. So does a cloud agent's (#4205, #4324): its
	 * cloud may hold a message this conversation does not show. One refused
	 * for a private detail never arrived, and is refused under its ID for
	 * good: it goes back through `restore`, which answers false to leave it. */
	async retryTurn(restore?: RestoreUnsentInput): Promise<void> {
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
			const found: AgentChatKept = {};
			if (!(await this.confirmSubmission(turn, routeAuthority, found))) {
				const cloud = this.snapshot.page?.place?.kind === "cloud";
				await this.deliver(
					turn,
					{},
					found.ended && !cloud ? "new_message" : "same_ids",
				);
			}
		} catch (error) {
			const { input, clientMessageId } = turn.request;
			if (privateRefusal(error) && restore && restore(input, error, clientMessageId) !== false)
				await this.release(turn);
			else
				this.update({ actionError: cloudInputRefusal(error, this.snapshot.page) ?? agentChatErrorMessage(error) });
			this.reconnectAfterActionFailure(error);
			throw error;
		} finally {
			this.update({ sending: false, retryTurnAvailable: !!this.retryableTurn });
		}
		void this.refresh();
	}

	/** Gives the retained send back through `restore`, which answers false to
	 * leave it retained. `forExit` names the provider's exit a composer
	 * returns it for with nobody asking. The backend may have queued it for
	 * the ended Chat with its answer lost, so it is looked up first, and one
	 * the conversation took is not returned. The session asks that once for
	 * that send and that exit, however many composers run over it and whenever
	 * each of them opens: a return whose record could not be retired has put
	 * the words in the draft already, and the next composer must not write
	 * them there again; one a draft could not take is not asked of the next
	 * either. The person's own Edit names no exit and always asks. */
	async editRetryableTurn(
		restore: RestoreRetainedInput,
		forExit?: string,
	): Promise<void> {
		if (this.snapshot.sending) return;
		const turn = this.retryableTurn;
		if (!turn) return;
		if (forExit !== undefined) {
			const key = agentChatSubmissionKey(turn);
			const unasked = JSON.stringify([forExit, key]);
			if (this.returnedUnasked === unasked || this.returnedRefused === key)
				return;
			this.returnedUnasked = unasked;
		}
		this.update({ sending: true });
		try {
			if (
				forExit !== undefined &&
				(await this.confirmSubmission(
					turn,
					this.requireConversationAuthority().routeAuthority,
				))
			) {
				this.update({
					retryTurnAvailable: !!this.retryableTurn,
					actionError: undefined,
				});
				return;
			}
			// Transfer the text synchronously before retiring its recovery record.
			// A window move can then capture the restored draft during persistence.
			if (restore(turn.request.input, turn.request.clientMessageId) === false)
				return;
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

	/** Skip a store-only refresh when this conversation's inputs are unchanged.
	 * Compare the complete normalized inputs since an edit can keep its ID. */
	mergePendingInputs(
		inputs: AgentChatSubmission[],
		onlyIfChanged = false,
	): boolean {
		const previous = this.listedInputs;
		this.listedInputs = inputs;
		const stored = new Set(inputs.map(agentChatSubmissionKey));
		let removed = false;
		// Replace persisted projections, retaining originals that never reached storage.
		if (!this.snapshot.sending) {
			for (const [key, entry] of this.pendingInputs) {
				if (entry.persisted && !stored.has(key)) {
					// A peer can retire our send before we ever list it.
					this.pendingInputs.delete(key);
					removed = true;
				}
			}
		}
		if (
			onlyIfChanged &&
			!removed &&
			inputs.length === previous.length &&
			inputs.every(
				(input, index) =>
					input === previous[index] ||
					JSON.stringify(input) === JSON.stringify(previous[index]),
			)
		)
			return false;
		for (const input of inputs)
			this.pendingInputs.set(agentChatSubmissionKey(input), {
				input,
				persisted: true,
			});
		this.update({});
		return true;
	}

	/** Whether the conversation took `input`, which is then no longer
	 * retained. `found` is told what it keeps of one it did not take. */
	async confirmSubmission(
		input: AgentChatSubmission,
		authority: DureBackendRouteAuthorityV1,
		found?: AgentChatKept,
	): Promise<boolean> {
		if (!submissionBelongsToRoute(input, authority)) return false;
		const { interactionSessionId, clientMessageId, turnId, runtime } =
			input.request;
		const inspect = (clientMessageId: string) =>
			this.client.inspectInput(
				{ schemaVersion: 1, interactionSessionId, clientMessageId },
				authority,
			);
		const took = (
			observation: Awaited<ReturnType<typeof inspect>>,
			clientMessageId: string,
		) =>
			observation !== null &&
			// A new turn the conversation refused at a turn boundary is queued
			// as the same input.
			(input.kind === "start" || observation.kind === "queued") &&
			sameAgentStartTurnIntent(
				{ ...input.request, clientMessageId },
				{
					...observation.intent,
					// A steer is kept under the running turn's ID.
					turnId,
					// `deliver_input` keeps input for the runtime the conversation
					// has then, which can be a later one than the page showed.
					...(input.kind === "start" ? { runtime } : {}),
				},
			) &&
			(observation.kind !== "turn" || observation.state === "accepted") &&
			(input.kind !== "edit" || observation.state === "dispatched");
		const kept = await inspect(clientMessageId);
		if (!took(kept, clientMessageId)) {
			if (found)
				found.ended =
					kept?.kind === "turn" &&
					(kept.state === "failed" || kept.state === "uncertain");
			// Input a turn failed to take, such as a refused steer, can wait in
			// the queue under a second ID.
			if (
				input.kind !== "start" ||
				kept?.kind !== "turn" ||
				kept.state !== "failed"
			)
				return false;
			const queuedId = requeuedInputId(clientMessageId);
			if (!took(await inspect(queuedId), queuedId)) return false;
		}
		await this.release(input);
		return true;
	}

	/** Asks the backend to take the turn; anything short of that throws. A
	 * new turn is asked for only on a backend without `deliver_input`.
	 * It goes in 0.4.0. */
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
