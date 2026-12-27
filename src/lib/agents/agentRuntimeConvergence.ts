import {
	DureAgentRuntimeChangeInProgress,
	DureAgentRuntimeChangeRefusal,
	type DureAgentRuntimeInspectResultV1,
} from "@/lib/ipc/dureAgentRuntime";
import type { DureAgentRuntimeObservationClient } from "@/lib/ipc/dureAgentRuntimeObservationClient";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import {
	clearsBySwitchingAgain,
	ownLoginFailure,
} from "../../../cli/lib/contracts/agent-login-failures.mjs";
import type {
	AgentRuntimeChange,
	AgentRuntimeChangeOutcome,
} from "../../../cli/lib/contracts/agent-runtime.mjs";

interface RuntimeConvergenceOptions {
	/** Explicit reads must not wait forever on a backend transition. */
	maxInspections?: number;
	shouldContinue?: () => boolean;
	wait?: (milliseconds: number) => Promise<void>;
}

/** The reads an explicit change makes of a runtime still transitioning before
 * it calls the change's outcome not confirmed. */
export const EXPLICIT_RUNTIME_INSPECTION_LIMIT = 4;

const defaultWait = (milliseconds: number) =>
	new Promise<void>((resolve) => globalThis.setTimeout(resolve, milliseconds));

/** Read-only convergence for initial attach, ordinary transitions, and an
 * already-consumed repair authorization. The durable backend remains the only
 * state machine; this helper merely waits for its next authoritative snapshot. */
export async function observeRuntimeConvergence<
	Observation extends DureAgentRuntimeInspectResultV1,
>(
	client: {
		inspect(agentId: string): Promise<Observation>;
	},
	agentId: string,
	options: RuntimeConvergenceOptions = {},
): Promise<Exclude<Observation, { state: "transitioning" }> | undefined> {
	let retryDelayMs = 50;
	let inspections = 0;
	const maxInspections = options.maxInspections ?? Number.POSITIVE_INFINITY;
	const shouldContinue = options.shouldContinue ?? (() => true);
	const wait = options.wait ?? defaultWait;
	while (shouldContinue() && inspections < maxInspections) {
		const observation = await client.inspect(agentId);
		inspections += 1;
		if (!shouldContinue()) return undefined;
		if (observation.state === "transitioning") {
			if (inspections >= maxInspections) return undefined;
			await wait(retryDelayMs);
			retryDelayMs = Math.min(retryDelayMs * 2, 1_000);
			continue;
		}
		return observation as Exclude<Observation, { state: "transitioning" }>;
	}
	return undefined;
}

/** The asks of one read that the backend's request deadline ends, as the
 * agent's lock is held by the change still running, before the read gives up
 * (#3702): `dure` asks as often. */
const READ_DEADLINE_ASKS = 3;

const isReadDeadline = (error: unknown) =>
	error instanceof DureBackendRequestError &&
	error.code === "backend_request_deadline_exceeded";

/** What a change that `failure` left unconfirmed became, read as above, by
 * the classifier `dure` reads it with (#2662, #2877): its runtime once that
 * is the change's result. Otherwise it rejects: with the backend's refusal as
 * a DureAgentRuntimeChangeRefusal when the runtime is still where the change
 * was asked from, so nothing changed; as a DureAgentRuntimeChangeInProgress
 * that is `under_way`, with its stage, when the backend still drives it, or
 * `unconfirmed` when no read answered in time, or none answered at all after
 * a request lost on its way; with `failure` as it is otherwise, as a request
 * lost on its way may still run. */
export async function observeRuntimeChange(
	client: Pick<DureAgentRuntimeObservationClient, "inspectChange">,
	read: { agentId: string; routeAuthority: DureBackendRouteAuthorityV1 },
	change: AgentRuntimeChange,
	failure: unknown,
	maxInspections: number,
) {
	const last: {
		outcome: AgentRuntimeChangeOutcome;
		stage?: string;
		timedOut?: true;
		answered?: true;
	} = { outcome: "unknown" };
	const ask = async (asks: number): ReturnType<typeof client.inspectChange> => {
		try {
			return await client.inspectChange(
				read.agentId,
				read.routeAuthority,
				change,
			);
		} catch (error) {
			if (!isReadDeadline(error)) throw error;
			if (asks < READ_DEADLINE_ASKS) return ask(asks + 1);
			last.timedOut = true;
			throw error;
		}
	};
	const converged = await observeRuntimeConvergence(
		{
			inspect: async () => {
				const answer = await ask(1);
				last.answered = true;
				last.outcome = answer.outcome;
				last.stage =
					answer.observed.state === "transitioning"
						? answer.observed.stage
						: undefined;
				return answer.observed;
			},
		},
		read.agentId,
		{ maxInspections },
	).catch(() => {
		// A read that ran out of time leaves what an earlier one found: the
		// change still running holds the agent's lock (#3702).
		if (!last.timedOut) last.outcome = "unknown";
		return undefined;
	});
	if (converged?.state === "stable" && last.outcome === "completed") {
		return converged;
	}
	if (
		last.outcome === "not_changed" &&
		failure instanceof DureBackendRequestError &&
		failure.failure.kind === "operation"
	) {
		throw new DureAgentRuntimeChangeRefusal(failure);
	}
	if (failure instanceof DureBackendRequestError) {
		if (last.outcome === "under_way")
			throw new DureAgentRuntimeChangeInProgress(
				failure,
				"under_way",
				last.stage,
			);
		// The backend's answer was lost and no read reached it either: the
		// change may have gone ahead, as `dure` says of one (#2662, #2877).
		if (
			last.timedOut ||
			(failure.failure.kind === "transport" && !last.answered)
		)
			throw new DureAgentRuntimeChangeInProgress(failure, "unconfirmed");
	}
	throw failure;
}

/** Sends a change that names a login, and once more when the backend refused
 * that login as added again since the change read it, and nothing changed:
 * #2877's "changed since I looked". Sent anew, it reads the login anew (#2662). */
export const sendOnceMoreForANewLogin = <T>(send: () => Promise<T>) =>
	send().catch((error: unknown) =>
		error instanceof DureAgentRuntimeChangeRefusal &&
		clearsBySwitchingAgain(ownLoginFailure(error.code))
			? send()
			: Promise.reject(error),
	);
