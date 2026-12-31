/**
 * Answering a phone that asked where an agent can go on with another provider,
 * or pressed on it (#2857).
 *
 * The move and its Cancel are the computer's own (`agentCredentialPort`,
 * `removeFromWaitingChange`). A phone never stops work and never answers a
 * question for the person: every move asks the agent's backend to wait for the
 * end of the turn, and what the computer would ask first is refused here.
 *
 * What the agent runs on, its mode and what waits for it are read from its
 * backend for every question, not from this window's store, which hears of
 * them later.
 */

import {
	isMoveAsking,
	isMoveAtLimit,
	isSwitchNotFailed,
	moveFolderQuestion,
} from "@/lib/agents/accountSwitchFailure";
import { inRecoveryGroup } from "@/lib/agents/accountRecoveryContract";
import type { AgentCredentialTransitionResult } from "@/lib/agents/agentCredentialTransition";
import type { AgentRuntimeTarget } from "@/lib/agents/agentRuntimeTransitionTarget";
import { agentCredentialReferenceId } from "@/lib/agents/agentLaunchCredential";
import { agentWaitingChange } from "@/lib/agents/agentRuntimeAtRest";
import { type AgentDisplayState, isFailedDisplayState } from "@/lib/agents/agentStateModel";
import type { TurnFailureReason } from "@/lib/agents/chat/turnFailureReason";
import type { AgentRuntimeAtRestV1 } from "@/lib/agents/agentRuntimeAtRestTypes";
import { providerMoveFailureReason, waitingMoveEnded } from "@/lib/agents/providerMove";
import { FOLDER_WAITING } from "@/lib/agents/startStepWords";
import type {
	HubProviderMoveDispatch,
	HubProviderMoveReply,
	ProviderMoveLoginReply,
	ProviderMoveOfferReply,
	ProviderMovePress,
} from "@/lib/hub/providerMoveWire";
import { answerBy } from "@/lib/hub/roundTripDispatch";
import { createSessionAccountReads, type SessionAccountReadPorts } from "@/lib/hub/sessionAccountReads";
import type { SessionAccountChoiceReply } from "@/lib/hub/sessionAccountWire";
import { t } from "@/lib/i18n";
import type { DureProviderPermissionModeV1 } from "@/lib/ipc/dureAgentRuntimeTypes";
import type { Agent, Provider } from "@/types";

/** What the agent's backend says of it now. */
export interface AgentOnItsBackend {
	readonly provider: string;
	readonly permissionMode: DureProviderPermissionModeV1;
	readonly atRest?: AgentRuntimeAtRestV1;
}

export interface ProviderMovePorts extends SessionAccountReadPorts {
	/** The provider its backend can move it to for a phone, if any. */
	readonly target: (agent: Agent) => Provider | undefined;
	/** Undefined for an agent that doesn't run. */
	readonly inspect: (agent: Agent) => Promise<AgentOnItsBackend | undefined>;
	/** What the agent does once it moved. */
	readonly after: (agent: Agent) => ProviderMoveOfferReply["after"];
	/** Moves it when its turn ends, or now at rest. */
	readonly move: (target: AgentRuntimeTarget, provider: Provider, accountId: string | null) => Promise<AgentCredentialTransitionResult>;
	/** Takes back exactly that waiting move, and fails where another waits. */
	readonly cancel: (target: AgentRuntimeTarget, changeId: string) => Promise<unknown>;
	readonly report: (requestId: string, reply: HubProviderMoveReply) => Promise<unknown>;
	readonly now?: () => number;
}

/** Finished presses kept for retries after a lost answer, as for an account
 * switch. */
const REMEMBERED_PRESSES = 32;

/** The causes the phone words itself (`waitingMoveEnded` words them here). */
const ENDED_CODES: Readonly<Record<string, ProviderMoveOfferReply["ended_code"]>> = {
	agent_runtime_wake_at_limit: "at_limit",
	[FOLDER_WAITING]: "folder_untrusted",
	deadline_passed: "still_working",
};

type Settled = Omit<HubProviderMoveReply, "offer" | "provider" | "session_id">;

interface Press {
	readonly target: AgentRuntimeTarget;
	readonly settled: Promise<Settled>;
}

const refused = (detail: string, code: string): Settled => ({ outcome: "refused", detail, code });

/** One login in the phone's document. It can be chosen only where nothing the
 * computer would ask or refuse stands in the way. */
function loginReply(choice: SessionAccountChoiceReply, onComputer: boolean): ProviderMoveLoginReply {
	const { usage, separateLimits, signedOut } = choice;
	const reason =
		choice.outsideProject !== undefined
			? "outside_project"
			: signedOut
				? "signed_out"
				: onComputer
					? "on_computer"
					: usage && usage.usedPercent >= 100
						? "at_limit"
						: undefined;
	return {
		...(choice.accountId !== null && { account_id: choice.accountId }),
		...(choice.label !== undefined && { label: choice.label }),
		...(choice.unnamed && { unnamed: true }),
		selectable: reason === undefined,
		...(reason && { reason }),
		...(usage && {
			usage: {
				used_percent: percent(usage.usedPercent),
				window: usage.window,
				...(usage.resetsIn !== undefined && { resets_in: usage.resetsIn }),
			},
		}),
		...(separateLimits && {
			separate_limits: separateLimits.map(({ name, usedPercent, window, resetsIn }) => ({
				...(name !== undefined && { name }),
				used_percent: percent(usedPercent),
				...(window && { window }),
				...(resetsIn !== undefined && { resets_in: resetsIn }),
			})),
		}),
		...(signedOut && {
			signed_out: {
				...(signedOut.sinceMs !== undefined && { since_ms: signedOut.sinceMs }),
				...(signedOut.lastSeen !== undefined && { last_seen: signedOut.lastSeen }),
			},
		}),
		...(choice.loginExpiresAtMs !== undefined && { login_expires_at_ms: choice.loginExpiresAtMs }),
		...(choice.outsideProject !== undefined && { outside_project: choice.outsideProject }),
	};
}

const percent = (value: number) => Math.min(100, Math.max(0, Math.round(value)));

function failure(error: unknown): Settled {
	const message = error instanceof Error ? error.message : String(error);
	if (isMoveAsking(error)) {
		const question = moveFolderQuestion(error);
		return { outcome: "asks_folder", detail: providerMoveFailureReason(message), ...(question && { folder_operation_id: question }) };
	}
	if (isSwitchNotFailed(error)) return { outcome: "in_progress", detail: providerMoveFailureReason(message) };
	return refused(providerMoveFailureReason(message), isMoveAtLimit(error) ? "at_limit" : "failed");
}

/** What an agent does once it moved, by its state and why its turn failed.
 * A turn that its login stopped goes on, as its backend decides it
 * (`AgentTurnFailureReasonV1::account_recovery_cause`). */
export function moveGoesOn(
	state: AgentDisplayState,
	stoppedBy: TurnFailureReason | undefined,
): ProviderMoveOfferReply["after"] {
	if (state === "waiting") return "waits_for_message";
	// A program that only asks for its sign-in at the start stopped no turn.
	if (!isFailedDisplayState(state) && state !== "signedOut" && state !== "exited") return "when_turn_ends";
	return state === "limit" || stoppedBy === "usage_limit" || stoppedBy === "rate_limit" || stoppedBy === "authentication_failed"
		? "goes_on"
		: "waits_for_message";
}

export function createHubProviderMoveAnswerer(ports: ProviderMovePorts): (dispatch: HubProviderMoveDispatch) => Promise<void> {
	const now = ports.now ?? Date.now;
	const reads = createSessionAccountReads(ports, now, false);
	const presses = new Map<string, Press>();

	const missing = () => refused(t("sessions.hubAccountSwitch.sessionMissing"), "session_missing");
	const unsupported = () => refused(t("sessions.hubProviderMove.unsupported"), "unsupported");
	const unread = () => refused(t("sessions.hubProviderMove.unread"), "unread");

	/** Where `agent` can go on, as its backend has it at this moment. */
	async function offerOf(agent: Agent, on: AgentOnItsBackend, until: number): Promise<ProviderMoveOfferReply | undefined> {
		const target = ports.target(agent);
		if (!target || on.provider !== agent.provider) return undefined;
		const base = {
			agent_id: agent.id,
			from_provider: agent.provider,
			to_provider: target,
			after: ports.after(agent),
		};
		const change = agentWaitingChange({ atRest: on.atRest, pendingCredentialSwitch: agent.pendingCredentialSwitch });
		const waits = change !== undefined && change.cause === undefined;
		if (waits && !change.moveTo) return { ...base, held: "other_change", logins: [] };
		if (on.permissionMode === "plan") return { ...base, held: "plan", logins: [] };
		// The same agent as on the other provider, with nothing of this one's.
		const there: Agent = {
			...agent,
			provider: target,
			credentialId: undefined,
			accountId: undefined,
			executionProfile: undefined,
			atRest: undefined,
			pendingCredentialSwitch: undefined,
		};
		const [own, other] = await Promise.all([reads.readRegistry(agent, until, false), reads.read(there, until, true)]);
		// Without both registries nothing says which logins are signed out or
		// in a group: the phone asks again.
		if (!own || !other?.registry) return undefined;
		const { registry } = other;
		const grouped = ({ policy, profiles }: typeof registry, id: string | undefined) =>
			inRecoveryGroup(policy?.groups, profiles, id);
		// A login in a recovery group moves only inside its group.
		const ownGrouped = grouped(own, agentCredentialReferenceId(agent));
		const usable = new Map(reads.poolOf(there, registry)?.choices.map((choice) => [choice.id, choice.blocked === undefined]));
		// The provider's own login is listed only where something was read of it:
		// an agent moved to one that never signed in would only wait there.
		const listed = other.choices.filter(
			(choice) =>
				choice.accountId !== null ||
				choice.signedOut ||
				choice.usage ||
				choice.separateLimits ||
				registry.defaultProviderIdentity !== undefined,
		);
		return {
			...base,
			logins: listed.map((choice) =>
				loginReply(
					choice,
					ownGrouped ||
						grouped(registry, choice.accountId ?? undefined) ||
						(choice.accountId !== null && usable.get(choice.accountId) === false),
				),
			),
			...(waits &&
				change.moveTo && {
					waiting: {
						change_id: change.id,
						...(change.moveTo.account.id !== null && { account_id: change.moveTo.account.id }),
					},
				}),
			...(change?.moveTo &&
				change.cause !== undefined && {
					ended: waitingMoveEnded(change.moveTo.provider, change.cause),
					ended_code: ENDED_CODES[change.cause],
				}),
		};
	}

	/** The answer with the agent as it stands after it. Its session may be
	 * another than the one the phone named. */
	async function answered(agent: Agent | undefined, settled: Settled, until: number): Promise<HubProviderMoveReply> {
		if (!agent) return settled;
		const on = await reads.watch(
			ports.inspect(agent).catch(() => undefined),
			until,
		);
		const offer = on && (await reads.watch(offerOf(agent, on, until), until));
		const sessionId = ports.sessionIdOf(agent);
		return {
			...settled,
			provider: on?.provider ?? agent.provider,
			// This window still holds the session it had on the other provider.
			...(sessionId !== undefined && (!on || on.provider === agent.provider) && { session_id: sessionId }),
			...(offer && { offer }),
		};
	}

	async function carryOut(agent: Agent, target: AgentRuntimeTarget, press: ProviderMovePress, sessionId: string, until: number): Promise<Settled> {
		const on = await ports.inspect(agent);
		if (press.wish.kind === "cancel") {
			const { change_id: id } = press.wish;
			const waits = (now: AgentOnItsBackend | undefined) => {
				const change = agentWaitingChange({ atRest: now?.atRest });
				return change?.moveTo !== undefined && change.cause === undefined && change.id === id;
			};
			const gone = refused(t("sessions.hubProviderMove.notWaiting"), "not_waiting");
			if (!waits(on)) return gone;
			try {
				await ports.cancel(target, id);
				return { outcome: "cancelled" };
			} catch (error) {
				// It was made, or another took its place, right before.
				if (!waits(await ports.inspect(agent))) return gone;
				throw error;
			}
		}
		const { from_provider: from, to_provider: to, account_id: account } = press.wish;
		if ((on?.provider ?? agent.provider) !== from) return { outcome: "already_elsewhere" };
		if (!on || ports.sessionIdOf(agent) !== sessionId) return missing();
		const offer = await offerOf(agent, on, until);
		if (!offer) return ports.target(agent) ? unread() : unsupported();
		if (offer.to_provider !== to) return unsupported();
		if (offer.held || offer.waiting) return refused(t("sessions.hubProviderMove.held"), offer.held ?? "other_change");
		const login = offer.logins.find((one) => (one.account_id ?? null) === account);
		if (!login?.selectable) return refused(t("sessions.hubProviderMove.loginUnavailable"), login?.reason ?? "account_missing");
		// The reads took time: an agent that moved meanwhile isn't switched to
		// another login of the provider it is on now.
		const current = ports.agentById(target);
		if (current?.provider !== from) return { outcome: "already_elsewhere" };
		if (ports.sessionIdOf(current) !== sessionId) return missing();
		const { kind } = await ports.move(target, to as Provider, account);
		return { outcome: kind === "scheduled" ? "scheduled" : "moved" };
	}

	async function decide(dispatch: HubProviderMoveDispatch, until: number): Promise<HubProviderMoveReply> {
		const { press, session_id: sessionId } = dispatch;
		if (!press) {
			const agent = ports.agentForSession(sessionId);
			if (!agent) return missing();
			if (!ports.target(agent)) return unsupported();
			const reply = await answered(agent, { outcome: "listed" }, until);
			return reply.offer ? reply : { ...reply, ...unread() };
		}
		// A retry reaches its own press, also once that press replaced the
		// session it named.
		let running = presses.get(press.action_id);
		if (!running) {
			// Only when the session is gone can a unique ID still tell us the
			// agent moved already or no longer has that waiting change.
			const agent = ports.agentForSession(sessionId) ?? ports.agentById({ agentId: press.agent_id });
			if (!agent || agent.id !== press.agent_id) return missing();
			const target = reads.targetOf(agent);
			running = { target, settled: carryOut(agent, target, press, sessionId, until).catch(failure) };
			presses.set(press.action_id, running);
			for (const oldest of presses.keys()) {
				if (presses.size <= REMEMBERED_PRESSES) break;
				presses.delete(oldest);
			}
		}
		const settled = await reads.watch(running.settled, until);
		// One that was under way already is asked for anew by the next press.
		if (settled?.outcome === "in_progress") presses.delete(press.action_id);
		return settled ? answered(ports.agentById(running.target), settled, until) : { outcome: "in_progress" };
	}

	return async (dispatch) => {
		const until = answerBy(dispatch, now());
		const reply = await decide(dispatch, until).catch((error: unknown): HubProviderMoveReply => failure(error));
		await ports.report(dispatch.request_id, reply);
	};
}
