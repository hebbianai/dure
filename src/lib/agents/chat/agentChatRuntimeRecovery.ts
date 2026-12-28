import type { ResendIds } from "./agentChatActionRequests";
import { agentChatErrorMessage } from "@/lib/agents/chat/agentChatConnectionError";
import type {
	AgentChatProviderResume,
	AgentChatRefusal,
	AgentChatSessionSnapshot,
	AgentChatSettledSnapshot,
	RestoreUnsentInput,
} from "@/lib/agents/chat/agentChatSessionView";
import {
	type AgentInteractionBindingV1,
	type AgentTimelinePageV1,
	sameAgentRuntimeFence,
} from "@/lib/agents/chat/agentConversationContract";
import {
	type ObservedProviderExit,
	observedProviderExit,
} from "@/lib/agents/chat/observedRuntimeFacts";
import { resumeLoginRefusal } from "@/lib/agents/ownLoginCause";
import { FOLDER_GONE } from "@/lib/agents/startStepWords";
import type { StructuredAgentWait } from "@/lib/agents/structuredAgentRuntime";
import type { DureAgentActivityWaitV1 } from "@/lib/ipc/dureAgentActivity";
import type { DureAgentConversationClient } from "@/lib/ipc/dureAgentConversation";
import {
	DureBackendRequestError,
	dureBackendAuthorityChanged,
	dureBackendRefused,
} from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { clearsBySwitchingAgain } from "../../../../cli/lib/contracts/agent-login-failures.mjs";

/** The backend has no runtime for the conversation: recovering one can help. */
export const runtimeUnavailable = (error: unknown) =>
	dureBackendRefused(error, "agent_conversation_runtime_unavailable");

/** What the backend's recover answered. `moved_on` is a refusal because the
 * runtime already changed since it was read (a conflict, which also covers a
 * stale credential, a busy source and a runtime conflict) or because the
 * route the request was fenced to changed; reading the conversation again
 * shows what it moved to. */
export type RecoverOutcome =
	| { readonly kind: "recovered"; readonly binding: AgentInteractionBindingV1 }
	| { readonly kind: "moved_on"; readonly refusal: DureBackendRequestError };

/** Asks the backend to reattach or relaunch the runtime behind `binding`, on
 * the same conversation. Session recovery reads the conversation again after
 * either outcome; the person's Resume also shows a `moved_on` refusal. Any
 * other refusal rejects. */
export async function recoverConversationRuntime(
	client: Pick<DureAgentConversationClient, "recover">,
	binding: AgentInteractionBindingV1,
	routeAuthority: DureBackendRouteAuthorityV1,
): Promise<RecoverOutcome> {
	try {
		return {
			kind: "recovered",
			binding: await client.recover(binding, routeAuthority),
		};
	} catch (error) {
		if (
			!dureBackendRefused(error, "agent_conversation_conflict") &&
			!dureBackendAuthorityChanged(error)
		)
			throw error;
		return { kind: "moved_on", refusal: error as DureBackendRequestError };
	}
}

type WaitingRestart =
	| { readonly kind: "resume" | "person" }
	| ({ readonly kind: "login" } & NonNullable<
			ReturnType<typeof resumeLoginRefusal>
	  >);

/** What keeps a Chat whose queued prompt waits on a person from starting
 * again, each with a Resume as the step (#3475): a Resume, a fix by a
 * person and then a Resume, or the session's own login, worded as a Resume
 * refused for that login reads (`resumeLoginRefusal`). Undefined for a kind
 * this app doesn't know and a login it doesn't word: those read as the
 * error they are. */
export function waitingRestart(
	wait: DureAgentActivityWaitV1 | undefined,
): WaitingRestart | undefined {
	if (wait?.kind === "resume" || wait?.kind === "person")
		return { kind: wait.kind };
	const login =
		wait?.kind === "login"
			? resumeLoginRefusal(wait.code, wait.check)
			: undefined;
	return login && { kind: "login", ...login };
}

/** An exit the composer answers. Without an exit row, it is the wait of
 * the conversation's queued prompt that a Resume can end (#3475): `itemId`
 * is that wait's attention, and `wait` what it waits on. */
export interface ChatProviderExit extends ObservedProviderExit {
	readonly wait?: DureAgentActivityWaitV1;
}

/** The exit the conversation still has to answer: the timeline's newest
 * exit, or without one the wait its backend reads (`runtimeWait`, #3475)
 * when a Resume can end it, unless a Resume relaunched the runtime the
 * conversation is bound to now. A backend before #807 records a relaunched
 * Claude's start only at its first input, so there the recover receipt is
 * what says it is up. */
export function currentProviderExit(snapshot: {
	readonly page?: Pick<AgentTimelinePageV1, "rows"> & {
		readonly binding: Pick<AgentInteractionBindingV1, "runtime">;
	};
	readonly providerResume?: AgentChatProviderResume;
	readonly runtimeWait?: StructuredAgentWait;
}): ChatProviderExit | undefined {
	const wait = snapshot.runtimeWait;
	const exit: ChatProviderExit | undefined =
		observedProviderExit(snapshot.page) ??
		(wait && waitingRestart(wait)
			? { itemId: wait.attentionId, reason: null, wait }
			: undefined);
	const resume = snapshot.providerResume;
	return exit &&
		resume?.state === "relaunched" &&
		resume.exitItemId === exit.itemId &&
		sameAgentRuntimeFence(resume.runtime, snapshot.page?.binding.runtime)
		? undefined
		: exit;
}

/** The Resume that `exit` shows. The backend starting the conversation again
 * for input it queued reads as a Resume that runs, whichever began it, while
 * input is queued and neither a wait nor a hold keeps the
 * backend from starting it. */
export function exitResume(
	session: Pick<AgentChatSettledSnapshot, "providerResume"> &
		Partial<
			Pick<AgentChatSettledSnapshot, "queuedMessages" | "startingForInput">
		> & { readonly runtimeWait?: StructuredAgentWait },
	exit: ChatProviderExit,
	nowMs: number = Date.now(),
): AgentChatProviderResume | undefined {
	const starting =
		session.startingForInput &&
		!session.runtimeWait &&
		!(exit.heldUntilMs !== undefined && nowMs < exit.heldUntilMs) &&
		session.queuedMessages?.some(({ notice }) => !notice);
	return starting
		? { exitItemId: exit.itemId, state: "resuming" }
		: session.providerResume;
}

/** The session controller's state and reads, as the operations it delegates
 * to need them. The controller builds it once. */
export interface AgentChatSessionPort {
	readonly client: Pick<DureAgentConversationClient, "recover">;
	snapshot(): AgentChatSessionSnapshot;
	update(
		patch: Pick<
			AgentChatSessionSnapshot,
			"providerResume" | "resentFailureItemId" | "refusedResends" | "answeredCloudQuestion" | "actionError"
		>,
	): void;
	authority(): {
		binding: AgentInteractionBindingV1;
		routeAuthority: DureBackendRouteAuthorityV1;
	};
	/** Reads the conversation again after the backend answered. */
	reobserve(): Promise<void>;
	/** The composer's send (`AgentChatSubmissionController.send`). */
	send(
		input: string,
		restore: RestoreUnsentInput,
		resend?: ResendIds,
	): Promise<void>;
}

function refusalOf(error: unknown): AgentChatRefusal {
	const message = agentChatErrorMessage(error);
	if (!(error instanceof DureBackendRequestError))
		return { code: message, message };
	if (
		dureBackendRefused(error, "agent_conversation_request_invalid") &&
		error.details?.reasonCode === FOLDER_GONE
	)
		return { code: error.code, message, folderGone: true };
	const login = resumeLoginRefusal(
		error.details?.reasonCode,
		error.details?.reasonCheck,
	);
	return login
		? {
				code: error.code,
				message: login.message,
				loginFailure: login.failure,
				...(login.check && { check: login.check }),
			}
		: { code: error.code, message };
}

/** Whether the account menu takes the session's current account again: the
 * exit the conversation still has to answer is for a login that choosing its
 * account again clears, as the Resume of it was refused or, before any
 * Resume answers it, as its queued prompt waits on (#2662, #3475). A later
 * exit, or a runtime running again, says nothing about that refusal. */
export function resumeChoosesAccountAgain(
	session: Parameters<typeof currentProviderExit>[0],
): boolean {
	const exit = currentProviderExit(session);
	const resume = session.providerResume;
	if (!exit) return false;
	if (resume?.exitItemId === exit.itemId)
		return (
			resume.state === "failed" &&
			clearsBySwitchingAgain(resume.refusal.loginFailure)
		);
	const waiting = waitingRestart(exit.wait);
	return waiting?.kind === "login" && clearsBySwitchingAgain(waiting.failure);
}

/** What the conversation's queued prompt waits on as its backend's activity
 * tier reads it now, and how to hear that reading change (#3475). */
export interface RuntimeWaitSource {
	read(): StructuredAgentWait | undefined;
	subscribe(listener: () => void): () => void;
}

/** How long a Resume that worked waits to hear its wait end. The activity
 * feed announces a change within 250 ms, so a reading that still holds the
 * wait after this says the Resume didn't end it. */
const WAIT_END_MS = 5_000;

/** Settles once `source` no longer reads the wait `attentionId`, or after
 * `WAIT_END_MS`. */
function waitEnds(source: RuntimeWaitSource, attentionId: string) {
	const ended = () => source.read()?.attentionId !== attentionId;
	return new Promise<void>((resolve) => {
		if (ended()) return resolve();
		const stop = () => {
			clearTimeout(timer);
			unsubscribe();
			resolve();
		};
		const timer = setTimeout(stop, WAIT_END_MS);
		const unsubscribe = source.subscribe(() => ended() && stop());
	});
}

/** Keeps a Resume's answer to a wait on the conversation's wait for as long
 * as it waits (#3475). A refusal can leave the prompt waiting under another
 * attention, as read within `WAIT_END_MS`, which the answer moves on to
 * while it has a Resume as its step. Any other change of the wait ends it,
 * as does a newer answer: a later failure, as recovery's own, says its own
 * words, and a later wait under the same attention starts unanswered. */
function followWait(
	port: AgentChatSessionPort,
	source: RuntimeWaitSource,
	answer: AgentChatProviderResume,
) {
	let current = answer;
	let moving = true;
	const moveEnds = setTimeout(() => {
		moving = false;
	}, WAIT_END_MS);
	const end = () => {
		clearTimeout(moveEnds);
		unsubscribe();
	};
	const unsubscribe = source.subscribe(() => {
		if (port.snapshot().providerResume !== current) return end();
		const wait = source.read();
		if (wait?.attentionId === current.exitItemId) return;
		if (moving && wait && waitingRestart(wait)) {
			current = { ...current, exitItemId: wait.attentionId };
			port.update({ providerResume: current });
			return;
		}
		end();
		port.update({ providerResume: undefined });
	});
}

/** Starts the runtime behind a Chat when its backend reads it as not running:
 * stopped by its person, hibernated, or parked for repair (#3631). Every
 * Resume of a Chat asks it here. Loaded on use, so that a Chat surface does
 * not carry the runtime transition machinery; one that cannot be loaded
 * starts nothing. */
export async function startStoppedChatRuntime(
	agentId: string,
	backendProfileId: string,
): Promise<boolean> {
	const owner = await import("@/lib/agents/agentRuntimeStart").catch(
		() => undefined,
	);
	return owner
		? owner.startStoppedAgentRuntime(agentId, backendProfileId)
		: false;
}

/** The binding a conversation runs on once its runtime was started. One that
 * cannot be read yet keeps the binding it had until the next reading. */
async function bindingAfterStart(
	port: AgentChatSessionPort,
	before: AgentInteractionBindingV1,
): Promise<AgentInteractionBindingV1> {
	try {
		await port.reobserve();
		return port.authority().binding;
	} catch {
		return before;
	}
}

/** Restarts the provider behind an exited conversation through the backend's
 * recover and classifies the outcome from its receipt, as `dure runs resume`
 * does: a new runtime fence was relaunched, the same fence was not
 * restarted, and a refusal is shown as the backend said it. Recover starts
 * no runtime that does not run; it refuses one as moved on. That runtime is
 * then started as its state calls for, and the start stands as the relaunch,
 * on the binding the conversation reads after it (#3631). A relaunch is read
 * again, because sends are fenced to the runtime the page is bound to; once
 * its start is on the timeline the exit is over and the Resume clears. Each
 * closing write answers only the exit this Resume was asked for. */
export async function resumeExitedProvider(
	port: AgentChatSessionPort,
	/** What the conversation's queued prompt waits on, which stands as the
	 * exit when the timeline shows none (#3475). */
	runtimeWait?: RuntimeWaitSource,
): Promise<void> {
	const before = port.snapshot();
	const exit = currentProviderExit({
		...before,
		runtimeWait: runtimeWait?.read(),
	});
	const running = before.providerResume;
	if (
		!exit ||
		(running?.exitItemId === exit.itemId &&
			(running.state === "resuming" || running.state === "relaunched"))
	)
		return;
	const { binding, routeAuthority } = port.authority();
	const settle = (next: AgentChatProviderResume | undefined) => {
		if (port.snapshot().providerResume?.exitItemId !== exit.itemId) return;
		port.update({ providerResume: next });
		// A final answer stays with the wait; a relaunch ends with it.
		const final = next?.state === "failed" || next?.state === "not_restarted";
		if (next && final && exit.wait && runtimeWait)
			followWait(port, runtimeWait, next);
	};
	port.update({
		providerResume: { exitItemId: exit.itemId, state: "resuming" },
	});
	let outcome: RecoverOutcome;
	let started = false;
	try {
		outcome = await recoverConversationRuntime(
			port.client,
			binding,
			routeAuthority,
		);
		started =
			outcome.kind === "moved_on" &&
			(await startStoppedChatRuntime(binding.agentId, routeAuthority.profileId));
	} catch (error) {
		settle({
			exitItemId: exit.itemId,
			state: "failed",
			refusal: refusalOf(error),
		});
		throw error;
	}
	if (started)
		outcome = {
			kind: "recovered",
			binding: await bindingAfterStart(port, binding),
		};
	if (outcome.kind === "moved_on") {
		settle({
			exitItemId: exit.itemId,
			state: "failed",
			refusal: refusalOf(outcome.refusal),
		});
		await port.reobserve();
		return;
	}
	const relaunched =
		started ||
		!sameAgentRuntimeFence(outcome.binding.runtime, binding.runtime);
	if (relaunched) {
		settle({
			exitItemId: exit.itemId,
			state: "relaunched",
			runtime: outcome.binding.runtime,
		});
		// A start already read the conversation it runs on.
		if (!started) await port.reobserve();
	}
	// A wait ends with the reading that drops it, which the feed may announce
	// after this answer, also when the Resume needed no relaunch: until then
	// the Resume keeps its strip away.
	if (exit.wait && runtimeWait) {
		await waitEnds(runtimeWait, exit.itemId);
		if (runtimeWait.read()?.attentionId !== exit.itemId)
			return settle(undefined);
	} else if (
		relaunched &&
		observedProviderExit(port.snapshot().page)?.itemId === exit.itemId
	)
		return;
	settle(
		relaunched
			? undefined
			: { exitItemId: exit.itemId, state: "not_restarted" },
	);
}
