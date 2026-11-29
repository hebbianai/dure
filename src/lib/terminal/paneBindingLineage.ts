// The one owner of what a pane remembers when the Session behind it
// changes. Every write that gives a pane another Session says which change it
// is:
//
// - `replacePaneBinding`: the pane's shell goes on in a new Session — Rehost
//   to the current build, the managed shell upgrade, the recovery of a dead
//   or stale shell, a conversion, a remote handoff and its return. The
//   Session the pane showed joins its lineage.
// - `attachPaneBinding`: the pane is pointed at another, unrelated Session (an
//   explicit attach). It started none of that Session's Runs, and the Runs of
//   the Sessions it showed are not that Session's either, so the lineage is
//   dropped. Re-applying the Session the pane shows keeps it.
// - `paneLineageParameter`: the lineage to carry into parameters built anew,
//   such as the Agent pane a converted shell becomes; and
//   `agentPaneLineageParameter`: the lineage an Agent pane keeps when its
//   parameters are rewritten (it has no binding of its own).
//
// A fact keyed on a Session the pane once showed can then follow the pane to
// what it is now: a Run started in a plain shell records the shell's Session
// as its parent (shellRelationNodes.ts). Recording happens only at these
// writes; nothing is inferred or back-filled. Pure; it reads and writes
// parameters only.
import { asRecord, nonEmptyString } from "@/lib/payloadGuards";

/** An Hmux Session a pane shows or showed. */
export interface PaneSessionRef {
	readonly sessionId: string;
	readonly workspaceId: string;
}

const LINEAGE_PARAMETER = "bindingLineage";

/** Enough for a shell rehosted at every update for days. The oldest Session
 * goes first, whether or not a live Run still names it: this module sees
 * only the pane, so such a Run then drops to the top level. */
const LINEAGE_LIMIT = 16;

function sessionRef(value: unknown): PaneSessionRef | undefined {
	const candidate = asRecord(value);
	return candidate &&
		nonEmptyString(candidate.sessionId) &&
		nonEmptyString(candidate.workspaceId)
		? { sessionId: candidate.sessionId, workspaceId: candidate.workspaceId }
		: undefined;
}

function sameSession(left: PaneSessionRef, right: PaneSessionRef): boolean {
	return (
		left.sessionId === right.sessionId && left.workspaceId === right.workspaceId
	);
}

function currentSession(params: object): PaneSessionRef | undefined {
	return sessionRef((params as Readonly<Record<string, unknown>>).binding);
}

/** The lineage parameter for `lineage`. Dockview merges a parameter update,
 * so an emptied lineage is cleared explicitly rather than omitted. */
function lineageParameter(
	params: object,
	lineage: readonly PaneSessionRef[],
): { bindingLineage?: readonly PaneSessionRef[] } {
	if (lineage.length > 0) return { [LINEAGE_PARAMETER]: lineage };
	return LINEAGE_PARAMETER in params ? { [LINEAGE_PARAMETER]: undefined } : {};
}

/** The Sessions a pane showed before the one its binding names, oldest
 * first. A malformed entry is dropped, which only loses that link. */
export function paneBindingLineage(params: object): readonly PaneSessionRef[] {
	const value = (params as Readonly<Record<string, unknown>>)[
		LINEAGE_PARAMETER
	];
	if (!Array.isArray(value)) return [];
	return value.flatMap((entry) => {
		const session = sessionRef(entry);
		return session ? [session] : [];
	});
}

/** The lineage parameter of a pane that goes on to show `next`: the Session
 * it shows now joins what it showed before, and `next` leaves it. */
export function paneLineageParameter(
	params: object,
	next: PaneSessionRef,
): { bindingLineage?: readonly PaneSessionRef[] } {
	const current = currentSession(params);
	const lineage = paneBindingLineage(params).filter(
		(session) =>
			!sameSession(session, next) &&
			!(current && sameSession(session, current)),
	);
	if (current && !sameSession(current, next)) lineage.push(current);
	return lineageParameter(params, lineage.slice(-LINEAGE_LIMIT));
}

/** The lineage parameter an Agent pane keeps as it is. Its Agent owns its
 * runtime, so a binding left in its parameters by an older client is not a
 * Session it shows and never joins the lineage. */
export function agentPaneLineageParameter(params: object): {
	bindingLineage?: readonly PaneSessionRef[];
} {
	const lineage = paneBindingLineage(params);
	return lineage.length > 0 ? { [LINEAGE_PARAMETER]: lineage } : {};
}

/** A pane's parameters once its shell goes on in `binding`'s Session. Every
 * other parameter stays. */
export function replacePaneBinding<
	Params extends object,
	Binding extends PaneSessionRef,
>(
	params: Params,
	binding: Binding,
): Omit<Params, "sessionId" | "binding"> & {
	sessionId: string;
	binding: Binding;
} {
	return {
		...params,
		sessionId: binding.sessionId,
		binding,
		...paneLineageParameter(params, binding),
	};
}

/** A pane's parameters once it is pointed at `binding`'s Session. Every other
 * parameter stays. */
export function attachPaneBinding<
	Params extends object,
	Binding extends PaneSessionRef,
>(
	params: Params,
	binding: Binding,
): Omit<Params, "sessionId" | "binding"> & {
	sessionId: string;
	binding: Binding;
} {
	const current = currentSession(params);
	return {
		...params,
		sessionId: binding.sessionId,
		binding,
		...(current && sameSession(current, binding)
			? {}
			: lineageParameter(params, [])),
	};
}
