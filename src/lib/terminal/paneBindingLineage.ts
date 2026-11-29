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
// - `convertedPaneLineageParameter`: the lineage of the Agent pane a shell
//   becomes when it is converted into an Agent; `agentPaneLineageParameter`:
//   the lineage an Agent pane keeps when its parameters are rewritten.
//
// A fact keyed on a Session the pane once showed can then follow the pane to
// what it is now: a Run started in a plain shell records the shell's Session
// as its parent (shellRelationNodes.ts). Recording happens only at these
// writes; nothing is inferred or back-filled.
//
// The lineage names what it was recorded for: the Session a shell pane went
// on in, or the Agent a converted pane holds. It counts only while the pane
// still shows exactly that, so a write that bypasses this module (an older
// client's attach after a downgrade, or a future direct write) loses links
// instead of making false ones.
//
// A converted Agent pane's lineage lives in that pane alone. It is lost when
// the pane is removed and opened again: the hide fallback that removes the
// panel, closing and reopening the Agent, or opening a shell for an exited
// Agent. Its Runs then drop to the top level, as before the lineage existed.
//
// Pure; it reads and writes parameters only.
import { asRecord, nonEmptyString } from "@/lib/payloadGuards";

/** An Hmux Session a pane shows or showed. */
export interface PaneSessionRef {
	readonly sessionId: string;
	readonly workspaceId: string;
}

/** What a lineage was recorded for: the Session a shell pane shows, or the
 * Agent a converted pane holds. */
type PaneLineageAnchor = PaneSessionRef | { readonly agentId: string };

/** A pane's stored lineage: the Sessions it showed, oldest first, and what it
 * was recorded for. */
export interface PaneLineageRecord {
	readonly through: PaneLineageAnchor;
	readonly sessions: readonly PaneSessionRef[];
}

const LINEAGE_PARAMETER = "bindingLineage";

/** Enough for a shell rehosted at every update for days. The oldest Session
 * goes first, whether or not a live Run still names it: this module sees
 * only the pane, so such a Run then drops to the top level. */
const LINEAGE_LIMIT = 16;

type LineageParameter = { bindingLineage?: PaneLineageRecord };

function sessionRef(value: unknown): PaneSessionRef | undefined {
	const candidate = asRecord(value);
	return candidate &&
		nonEmptyString(candidate.sessionId) &&
		nonEmptyString(candidate.workspaceId)
		? { sessionId: candidate.sessionId, workspaceId: candidate.workspaceId }
		: undefined;
}

function anchorOf(value: unknown): PaneLineageAnchor | undefined {
	const candidate = asRecord(value);
	if (candidate && "agentId" in candidate) {
		return nonEmptyString(candidate.agentId)
			? { agentId: candidate.agentId }
			: undefined;
	}
	return sessionRef(value);
}

function sameSession(left: PaneSessionRef, right: PaneSessionRef): boolean {
	return (
		left.sessionId === right.sessionId && left.workspaceId === right.workspaceId
	);
}

function sameAnchor(
	left: PaneLineageAnchor,
	right: PaneLineageAnchor,
): boolean {
	if ("agentId" in left || "agentId" in right) {
		return (
			"agentId" in left && "agentId" in right && left.agentId === right.agentId
		);
	}
	return sameSession(left, right);
}

function params(value: object): Readonly<Record<string, unknown>> {
	return value as Readonly<Record<string, unknown>>;
}

/** What a pane shows now: the Agent its reference names, else the Session its
 * binding names. A binding beside an Agent reference is an older client's
 * leftover, never a Session the pane shows. */
function paneAnchor(value: object): PaneLineageAnchor | undefined {
	const agentRef = asRecord(params(value).agentRef);
	if (agentRef) return anchorOf(agentRef);
	return sessionRef(params(value).binding);
}

/** The stored lineage, as recorded, if it is well formed. A malformed entry
 * is dropped, which only loses that link. */
function storedLineage(value: object): PaneLineageRecord | undefined {
	const stored = asRecord(params(value)[LINEAGE_PARAMETER]);
	const through = anchorOf(stored?.through);
	if (!through || !Array.isArray(stored?.sessions)) return undefined;
	return {
		through,
		sessions: stored.sessions.flatMap((entry) => {
			const session = sessionRef(entry);
			return session ? [session] : [];
		}),
	};
}

function lineageFor(value: object, anchor: PaneLineageAnchor | undefined) {
	const stored = storedLineage(value);
	return anchor && stored && sameAnchor(stored.through, anchor)
		? stored.sessions
		: [];
}

/** The lineage parameter for `sessions` recorded for `through`. Dockview
 * merges a parameter update, so an emptied lineage is cleared explicitly
 * rather than omitted. */
function lineageParameter(
	value: object,
	through: PaneLineageAnchor,
	sessions: readonly PaneSessionRef[],
): LineageParameter {
	if (sessions.length > 0) {
		return {
			[LINEAGE_PARAMETER]: {
				through,
				sessions: sessions.slice(-LINEAGE_LIMIT),
			},
		};
	}
	return LINEAGE_PARAMETER in value ? { [LINEAGE_PARAMETER]: undefined } : {};
}

/** The Sessions a shell pane will have shown once it goes on in `next`: what
 * it showed before, with the Session its binding names now. */
function sessionsAfter(value: object, next: PaneSessionRef): PaneSessionRef[] {
	const current = sessionRef(params(value).binding);
	const sessions = lineageFor(value, current).filter(
		(session) =>
			!sameSession(session, next) &&
			!(current && sameSession(session, current)),
	);
	if (current && !sameSession(current, next)) sessions.push(current);
	return sessions;
}

/** The Sessions a pane showed before what it shows now, oldest first; none
 * when the lineage was recorded for something else. */
export function paneBindingLineage(value: object): readonly PaneSessionRef[] {
	return lineageFor(value, paneAnchor(value));
}

/** A pane's parameters once its shell goes on in `binding`'s Session. Every
 * other parameter stays. */
export function replacePaneBinding<
	Params extends object,
	Binding extends PaneSessionRef,
>(
	value: Params,
	binding: Binding,
): Omit<Params, "sessionId" | "binding"> & {
	sessionId: string;
	binding: Binding;
} {
	const through = {
		sessionId: binding.sessionId,
		workspaceId: binding.workspaceId,
	};
	return {
		...value,
		sessionId: binding.sessionId,
		binding,
		...lineageParameter(value, through, sessionsAfter(value, binding)),
	};
}

/** A pane's parameters once it is pointed at `binding`'s Session. Every other
 * parameter stays. */
export function attachPaneBinding<
	Params extends object,
	Binding extends PaneSessionRef,
>(
	value: Params,
	binding: Binding,
): Omit<Params, "sessionId" | "binding"> & {
	sessionId: string;
	binding: Binding;
} {
	const current = sessionRef(params(value).binding);
	return {
		...value,
		sessionId: binding.sessionId,
		binding,
		...(current && sameSession(current, binding)
			? {}
			: lineageParameter(value, binding, [])),
	};
}

/** The lineage of the Agent pane a shell pane becomes, holding `agentId`
 * whose runtime goes on in `next`: what the shell showed, with the Session
 * it showed until now. */
export function convertedPaneLineageParameter(
	value: object,
	agentId: string,
	next: PaneSessionRef,
): LineageParameter {
	const sessions = sessionsAfter(value, next);
	return sessions.length > 0
		? lineageParameter(value, { agentId }, sessions)
		: {};
}

/** The lineage an Agent pane holding `agentId` keeps when its parameters are
 * rewritten: what was recorded for that Agent. */
export function agentPaneLineageParameter(
	value: object,
	agentId: string,
): LineageParameter {
	const sessions = lineageFor(value, { agentId });
	return sessions.length > 0
		? lineageParameter(value, { agentId }, sessions)
		: {};
}
