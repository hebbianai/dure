// The one owner of replacing the Session behind a terminal pane. Rehost to
// the current build, the managed shell upgrade, standalone recovery, a
// conversion and a remote handoff each give a pane a new Session; they all
// commit the pane's parameters through `replacePaneBinding`, which records
// the Session the pane showed until then. A fact keyed on a Session the pane
// once showed can then follow the pane to the Session it shows now: a Run
// started in a plain shell records the shell's Session as its parent
// (shellRelationNodes.ts). Pure; it reads and writes parameters only.
import { asRecord, nonEmptyString } from "@/lib/payloadGuards";

/** An Hmux Session a pane shows or showed. */
export interface PaneSessionRef {
	readonly sessionId: string;
	readonly workspaceId: string;
}

const LINEAGE_PARAMETER = "bindingLineage";

/** Enough for a shell rehosted at every update for days; the oldest go
 * first. */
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

/** A pane's parameters once its binding names `binding`'s Session: the
 * Session it showed until now joins its lineage, and one it shows again
 * leaves it. Applying the Session the pane already shows changes no
 * lineage. Every other parameter stays. */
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
	const current = sessionRef(
		(params as Readonly<Record<string, unknown>>).binding,
	);
	const lineage = paneBindingLineage(params).filter(
		(session) =>
			!sameSession(session, binding) &&
			!(current && sameSession(session, current)),
	);
	if (current && !sameSession(current, binding)) lineage.push(current);
	const recorded = lineage.slice(-LINEAGE_LIMIT);
	return {
		...params,
		sessionId: binding.sessionId,
		binding,
		// Dockview merges a parameter update, so an emptied lineage is
		// cleared explicitly rather than omitted.
		...(recorded.length > 0 || LINEAGE_PARAMETER in params
			? { [LINEAGE_PARAMETER]: recorded.length > 0 ? recorded : undefined }
			: {}),
	};
}
