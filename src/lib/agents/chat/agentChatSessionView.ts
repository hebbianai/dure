import { shallow } from "zustand/shallow";
import type { CloudInputRefusal } from "./agentChatConnectionError";
import type { AgentChatDraftIdentity } from "@/lib/agents/chat/agentChatDraftStoreSlice";
import type { AgentChatActiveTurnV1 } from "@/lib/agents/chat/agentChatProjection";
import type {
	AgentGoalUpdateV1,
	AgentProviderRuntimeFenceV1,
	AgentQueuedInputV1,
	AgentTimelineItemBodyV1,
	AgentTimelineLiveTextV1,
	AgentTimelinePageV1,
	AgentTimelineSettledPageV1,
} from "@/lib/agents/chat/agentConversationContract";
import type { StructuredAgentWait } from "@/lib/agents/structuredAgentRuntime";
import type { ProviderConversationActivity } from "@/lib/ipc/conversations";
import type { BackendWait } from "@/lib/ipc/dureBackend";

/** Puts retained input back into a draft. False leaves it retained. */
export type RestoreRetainedInput = (
	input: string,
	clientMessageId: string,
) => unknown;

/** Puts input the session did not deliver back into a draft, with why, and
 * the ID it was sent under where the session had retained it. False says the
 * draft did not take it. */
export type RestoreUnsentInput = (
	input: string,
	error: unknown,
	clientMessageId?: string,
) => unknown;

type AgentChatSessionPhase = "detached" | "connecting" | "ready" | "error";

/** A refusal from the backend, as it said it: its code and its message. */
export interface AgentChatRefusal {
	readonly code: string;
	readonly message: string;
	/** Resume found that the original working directory no longer exists. */
	readonly folderGone?: true;
	/** The session's own login failure a Resume was refused for, one of
	 * `AGENT_LOGIN_FAILURES` (#2662). */
	readonly loginFailure?: string;
	/** The check of the account's folder `message` names, with its fix: the
	 * sentence says all a person needs, so the code isn't shown (#2662). */
	readonly check?: string;
}

/** The person's Resume of the provider behind an exited conversation, for
 * the exit it answers (`ObservedProviderExit.itemId`). A later exit is a new
 * episode that this one says nothing about. The backend's receipt decides
 * the outcome: `relaunched` names the runtime it started, `not_restarted`
 * means it kept the same one, and `failed` carries its refusal. */
export type AgentChatProviderResume = { readonly exitItemId: string } & (
	| { readonly state: "resuming" | "not_restarted" }
	| { readonly state: "relaunched"; readonly runtime: AgentProviderRuntimeFenceV1 }
	| { readonly state: "failed"; readonly refusal: AgentChatRefusal }
);

export interface AgentChatSessionSnapshot {
	phase: AgentChatSessionPhase;
	page?: AgentTimelinePageV1;
	activeTurn?: AgentChatActiveTurnV1;
	error?: string;
	actionError?: string | CloudInputRefusal;
	reconnecting: boolean;
	backendWait?: BackendWait;
	backendServer?: string;
	sending: boolean;
	savingGoal: boolean;
	goalError?: string;
	retryTurnAvailable: boolean;
	/** The failed turn (`latestFailure.itemId`) whose message was sent again,
	 * or whose agent was told to go on.
	 * A read from before that send still names the failure, and must not
	 * invite a second one. */
	resentFailureItemId?: string;
	/** Only definite provider refusals consume a resend ID without taking
	 * the message. A lost answer must never advance this count. */
	refusedResends?: ReadonlyMap<string, number>;
	/** The changes left in the cloud (`openCloudQuestion`) that the person
	 * answered for: a yes that was sent, or Not now. */
	answeredCloudQuestion?: string;
	/** The runtime for which the backend last refused the composer's input, as
	 * it does for a Chat its person stopped. A Resume starts another one. */
	inputRefusedFor?: AgentProviderRuntimeFenceV1;
	/** The backend said lately that it starts the conversation's provider again
	 * for input it queued (`relaunching`). Whether it still does:
	 * `exitResume`. */
	startingForInput?: boolean;
	answeringRequestId?: string;
	interrupting: boolean;
	loadingOlder: boolean;
	olderHistoryError?: string;
	/** Accepted input awaiting execution in the conversation service. */
	queuedMessages: readonly AgentQueuedInputV1[];
	/** Local edits whose original input has not yet reached its draft. */
	pendingQueueEdits?: readonly Pick<
		AgentQueuedInputV1,
		"clientMessageId" | "preview"
	>[];
	queuedMoreAfter?: number | null;
	loadingQueued?: boolean;
	providerResume?: AgentChatProviderResume;
}

/** A session without the text its running turn is still writing, which changes
 * several times a second and which only the transcript shows. */
export interface AgentChatSettledSnapshot
	extends Omit<AgentChatSessionSnapshot, "page"> {
	page?: AgentTimelineSettledPageV1;
	/** First sequence covered by the controller's uninterrupted reads. A hidden
	 * pane may skip several complete pages of transcript between renders. */
	continuousFrom?: number;
}

/** What `next` says without its live text: `previous` itself when nothing else
 * changed, so its readers do not draw again for a streamed word. */
export function settledAgentChatSnapshot(
	previous: AgentChatSettledSnapshot | undefined,
	next: AgentChatSessionSnapshot,
): AgentChatSettledSnapshot {
	const settled: AgentChatSettledSnapshot = { ...next };
	if (next.page) {
		const { liveText: _, ...page } = next.page;
		const before = previous?.page;
		settled.page = before && shallow(before, page) ? before : page;
		const first = page.rows[0]?.cursor.sequence;
		settled.continuousFrom =
			before &&
			before.finalCursor.epoch === page.finalCursor.epoch &&
			before.binding.providerConversationRef === page.binding.providerConversationRef &&
			first !== undefined &&
			first <= before.finalCursor.sequence + 1
				? previous.continuousFrom ?? first
				: first;
	}
	return previous && shallow(previous, settled) ? previous : settled;
}

/** A hidden pane still acts on provider evidence, approvals, failures and
 * lifecycle events. Only transcript content may wait. Compare retained rows
 * as well as additions: trimming an approval off the tail matters too. */
const transcriptContent = new Set<AgentTimelineItemBodyV1["type"]>([
	"message",
	"reasoning",
	"tool",
	"tool_input",
]);

function paneRows(page: AgentTimelineSettledPageV1) {
	return page.rows.filter(({ item }) => !transcriptContent.has(item.body.type));
}

function onlyTranscriptChanged(
	previous: AgentChatSettledSnapshot,
	next: AgentChatSettledSnapshot,
): boolean {
	const { page: before, continuousFrom: _oldFrom, ...prior } = previous;
	const { page: after, continuousFrom: _newFrom, ...current } = next;
	if (!before || !after || !shallow(prior, current)) return false;
	const { rows: _oldRows, finalCursor: _oldCursor, ...oldFacts } = before;
	const { rows: _newRows, finalCursor: _newCursor, ...newFacts } = after;
	return (
		shallow(oldFacts, newFacts) && shallow(paneRows(before), paneRows(after))
	);
}

/** One reader per hidden view. The controller and its activity observer
 * keep the full timeline. Revealing the view discards this reader and
 * reads the controller directly on the very first render. */
export function hiddenChatSnapshotReader(read: () => AgentChatSettledSnapshot) {
	let lastRead: AgentChatSettledSnapshot;
	let published: AgentChatSettledSnapshot;
	return () => {
		const next = read();
		if (lastRead !== next) {
			if (!lastRead || !onlyTranscriptChanged(lastRead, next)) published = next;
			lastRead = next;
		}
		return published;
	};
}

/** The text a running turn is still writing, for the one component that
 * shows it. */
export interface AgentChatLiveText {
	subscribe(listener: () => void): () => void;
	read(): readonly AgentTimelineLiveTextV1[];
}

interface AgentChatSessionActions {
	putGoal(update: AgentGoalUpdateV1): Promise<boolean>;
	retryConnection(): void;
	loadOlder(): Promise<void>;
	/** The provider history page that ends `before` a transcript cursor and
	 * starts no earlier than `after`: older than the seeded timeline, or in a
	 * gap between its rows; null when this session cannot read it. */
	readProviderHistory(
		before: number,
		after?: number,
	): Promise<ProviderConversationActivity | null>;
	/** Into the running turn while one runs, a new turn otherwise, and the
	 * conversation's queue at a turn boundary. A send the session cannot
	 * confirm is retained, offered as Retry or Edit; input it neither
	 * delivered nor retained goes back through `restore` with the error, and
	 * so does input the backend refused, retained where the draft can't take it.
	 * `editOf` is the input ID of the Work message this one edits. */
	send(
		input: string,
		restore?: RestoreUnsentInput,
		editOf?: string,
	): Promise<void>;
	/** Sends the latest failed turn's own message again, at most once for
	 * that failure (`canResendFailedTurn`); `goOn` sends that instead, which
	 * tells the agent to go on (`canGoOnFromFailedTurn`). */
	resendFailedTurn(goOn?: string): Promise<void>;
	/** Sends the message `clientMessageId` again as a new one, after Dure
	 * could not confirm its delivery: only while the session
	 * can send it again, and at most once (`unconfirmedToSendAgain`). */
	sendUnconfirmedAgain(clientMessageId: string): Promise<void>;
	queueMessage?(input: string): Promise<void>;
	/** Answers whether to bring a turn's changes from the cloud, while
	 * `itemId`'s is the open question: `message` asks the agent for them,
	 * none is Not now. */
	answerCloudQuestion(itemId: string, message?: string): Promise<void>;
	/** Full input for copying without changing the queue. */
	readQueuedMessage?(clientMessageId: string): Promise<string>;
	dequeueMessage(
		clientMessageId: string,
		restore?: (input: string) => boolean,
	): Promise<string>;
	loadMoreQueued(): Promise<void>;
	/** Sends the retained input again under its ID. Input the backend now
	 * refuses for a private detail goes back through `restore`, as a send's. */
	retryTurn(restore?: RestoreUnsentInput): Promise<void>;
	/** Returns the send kept unconfirmed to its draft. `forExit` names the
	 * provider's exit a composer returns it for with nobody asking: the
	 * session does that once per exit, whichever of its composers asks. */
	editRetryableTurn(
		restore: RestoreRetainedInput,
		forExit?: string,
	): Promise<void>;
	answerPending(requestId: string, answer: unknown): Promise<void>;
	interrupt(): Promise<void>;
	/** Restarts the exited provider on the same conversation, or the
	 * runtime its queued prompt waits on (`runtimeWait`). */
	resumeProvider(): Promise<void>;
	dismissActionError(): void;
}

/** Stable presentation contract consumed by chat surfaces and composers. */
export type AgentChatSessionView = AgentChatSettledSnapshot &
	AgentChatSessionActions & {
		readonly draftIdentity: AgentChatDraftIdentity;
		readonly liveText: AgentChatLiveText;
		/** What the conversation's queued prompt waits on, as its backend's
		 * activity tier reads it (#3475); absent while it waits on nobody. */
		readonly runtimeWait?: StructuredAgentWait;
	};
