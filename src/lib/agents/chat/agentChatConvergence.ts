import {
	type AgentInteractionBindingV1,
	type AgentTimelinePageV1,
	type AgentTimelineRowV1,
	sameAgentRuntimeFence,
} from "@/lib/agents/chat/agentConversationContract";
import {
	needsResetForDeletedMessage,
	reconcileDeletedMessageRow,
} from "@/lib/agents/chat/deletedMessage";
import {
	needsResetForConfirmedDelivery,
	reconcileSettledDeliveryRow,
	settleConfirmedDeliveries,
} from "@/lib/agents/chat/unconfirmedDelivery";

function sameRuntimeAuthority(
	left: AgentInteractionBindingV1,
	right: AgentInteractionBindingV1,
): boolean {
	const sameExecutionProfile =
		left.executionProfile.kind === right.executionProfile.kind &&
		(left.executionProfile.kind === "provider_default" ||
			(right.executionProfile.kind === "credential_reference" &&
				left.executionProfile.reference_id ===
					right.executionProfile.reference_id &&
				left.executionProfile.credential_generation ===
					right.executionProfile.credential_generation));
	return (
		left.schemaVersion === right.schemaVersion &&
		left.interactionSessionId === right.interactionSessionId &&
		left.agentId === right.agentId &&
		left.providerId === right.providerId &&
		sameExecutionProfile &&
		(left.providerConversationRef === null ||
			right.providerConversationRef === null ||
			left.providerConversationRef === right.providerConversationRef) &&
		sameAgentRuntimeFence(left.runtime, right.runtime) &&
		left.timelineEpoch === right.timelineEpoch &&
		left.createdAtMs === right.createdAtMs
	);
}

function assertExpectedAgentChatPage(
	page: AgentTimelinePageV1,
	expected: { agentId: string; interactionSessionId: string },
): void {
	if (
		page.binding.agentId !== expected.agentId ||
		page.binding.interactionSessionId !== expected.interactionSessionId
	) {
		throw new Error("agent_chat_binding_mismatch");
	}
}

/** A complete authoritative tail snapshot replaces the local projection. A
 * response that finished after a newer read is harmlessly ignored. */
export function convergeAgentChatPage(
	current: AgentTimelinePageV1 | undefined,
	next: AgentTimelinePageV1,
	expected: { agentId: string; interactionSessionId: string },
): AgentTimelinePageV1 {
	assertExpectedAgentChatPage(next, expected);
	if (!current) return next;
	if (next.binding.bindingRevision < current.binding.bindingRevision) {
		return current;
	}
	if (
		next.binding.bindingRevision === current.binding.bindingRevision &&
		!sameRuntimeAuthority(current.binding, next.binding)
	) {
		throw new Error("agent_chat_runtime_fence_conflict");
	}
	if (
		next.binding.timelineEpoch === current.binding.timelineEpoch &&
		next.finalCursor.sequence < current.finalCursor.sequence
	) {
		return current;
	}
	return next;
}

/** Whether two values the backend sent read the same. */
function sameAsSent(left: unknown, right: unknown): boolean {
	return left === right || JSON.stringify(left) === JSON.stringify(right);
}

/** `row` without its input when it is a running call's. */
function withoutRunningInput(row: AgentTimelineRowV1): AgentTimelineRowV1 {
	const { body } = row.item;
	return body.type === "tool" && body.state === "running"
		? { ...row, item: { ...row.item, body: { ...body, input: null } } }
		: row;
}

/** The one row that two reads of the same sequence say, or undefined when they
 * contradict each other. The backend clears a running call's input once the
 * ended call has it, so a later read may lack it; the copy with it is kept. */
function agreedRow(
	left: AgentTimelineRowV1,
	right: AgentTimelineRowV1,
): AgentTimelineRowV1 | undefined {
	if (sameAsSent(left, right)) return left;
	const settled =
		reconcileSettledDeliveryRow(left, right, sameAsSent) ??
		reconcileDeletedMessageRow(left, right);
	if (settled) return settled;
	const cleared = withoutRunningInput(left);
	if (!sameAsSent(cleared, withoutRunningInput(right))) return undefined;
	if (sameAsSent(cleared, right)) return left;
	return sameAsSent(cleared, left) ? right : undefined;
}

/** A read counts only for the messages whose rows it returned, so what two
 * reads say stands together, the later one's word first. */
function omittedTogether(earlier: AgentTimelinePageV1, later: AgentTimelinePageV1) {
	const [before, after] = [earlier.privateDetailsOmitted, later.privateDetailsOmitted];
	const privateDetailsOmitted =
		before && Object.entries(after ?? {}).some(([id, count]) => before[id] !== count)
			? { ...before, ...after }
			: (before ?? after);
	return privateDetailsOmitted ? { privateDetailsOmitted } : {};
}

/** Prepends one authoritative `before` page without letting the historical
 * read replace a newer live head. `requested` is the snapshot whose oldest
 * cursor formed the request; retaining it closes the seam if an `after` read
 * advanced and trimmed that cursor while the history request was in flight. */
export function convergeAgentChatHistory(
	current: AgentTimelinePageV1,
	requested: AgentTimelinePageV1,
	older: AgentTimelinePageV1,
	expected: { agentId: string; interactionSessionId: string },
): AgentTimelinePageV1 {
	assertExpectedAgentChatPage(current, expected);
	assertExpectedAgentChatPage(requested, expected);
	assertExpectedAgentChatPage(older, expected);
	if (
		!sameRuntimeAuthority(current.binding, requested.binding) ||
		!sameRuntimeAuthority(current.binding, older.binding)
	) {
		throw new Error("agent_chat_runtime_fence_conflict");
	}
	const requestedCursor = requested.rows[0]?.cursor;
	if (
		!requestedCursor ||
		requestedCursor.epoch !== current.binding.timelineEpoch
	) {
		throw new Error("agent_chat_history_cursor_unavailable");
	}
	if (
		older.rows.some(
			(row) =>
				row.cursor.epoch !== requestedCursor.epoch ||
				row.cursor.sequence >= requestedCursor.sequence,
		) ||
		older.finalCursor.epoch !== requestedCursor.epoch ||
		older.finalCursor.sequence !==
			(older.rows[0]?.cursor.sequence ?? requestedCursor.sequence) ||
		(older.hasMore && older.rows.length === 0)
	) {
		throw new Error("agent_chat_history_cursor_invalid");
	}

	const bySequence = new Map<number, AgentTimelineRowV1>();
	for (const row of [...older.rows, ...requested.rows, ...current.rows]) {
		const existing = bySequence.get(row.cursor.sequence);
		const agreed = existing ? agreedRow(existing, row) : row;
		if (!agreed) throw new Error("agent_chat_history_row_conflict");
		bySequence.set(row.cursor.sequence, agreed);
	}
	const rows = settleConfirmedDeliveries(
		[...bySequence.values()].sort(
			(left, right) => left.cursor.sequence - right.cursor.sequence,
		),
		current.rows,
	);
	if (
		rows.some(
			(row) =>
				row.cursor.epoch !== current.binding.timelineEpoch ||
				row.cursor.sequence > current.finalCursor.sequence,
		)
	) {
		throw new Error("agent_chat_history_sequence_invalid");
	}
	return {
		...current,
		...omittedTogether(older, current),
		binding:
			older.binding.bindingRevision > current.binding.bindingRevision
				? older.binding
				: current.binding,
		rows,
		hasMore: older.hasMore,
	};
}

/** Converges one cursor-relative `after` page onto the retained tail. Unlike a
 * complete tail read, the delta cannot replace runtime authority or historical
 * rows. Live text, pending requests, and the active turn are complete
 * replaceable snapshots on every read; durable rows append monotonically under
 * the caller's retention policy. What a read says again keeps its object, so
 * a reader can tell by identity that only the live text grew. */
export function convergeAgentChatDelta(
	current: AgentTimelinePageV1,
	delta: AgentTimelinePageV1,
	expected: { agentId: string; interactionSessionId: string },
	maximumRows?: number,
): AgentTimelinePageV1 {
	assertExpectedAgentChatPage(delta, expected);
	if (!sameRuntimeAuthority(current.binding, delta.binding)) {
		throw new Error("agent_chat_runtime_fence_conflict");
	}
	if (delta.binding.bindingRevision < current.binding.bindingRevision) {
		return current;
	}
	if (delta.finalCursor.sequence < current.finalCursor.sequence) return current;

	let sequence = current.finalCursor.sequence;
	for (const row of delta.rows) {
		if (
			row.cursor.epoch !== current.binding.timelineEpoch ||
			row.cursor.sequence <= sequence
		) {
			throw new Error("agent_chat_delta_sequence_invalid");
		}
		sequence = row.cursor.sequence;
	}
	if (
		sequence !== delta.finalCursor.sequence ||
		(delta.hasMore && delta.rows.length === 0)
	) {
		throw new Error("agent_chat_delta_cursor_invalid");
	}

	if (
		needsResetForConfirmedDelivery(current.rows, delta.rows) ||
		needsResetForDeletedMessage(current.rows, delta.rows)
	) {
		throw new Error("agent_chat_timeline_reset_required");
	}
	const baseRows = settleConfirmedDeliveries(current.rows, delta.rows);
	const combinedRows =
		delta.rows.length === 0 ? baseRows : [...baseRows, ...delta.rows];
	const rows =
		maximumRows !== undefined && combinedRows.length > maximumRows
			? combinedRows.slice(-maximumRows)
			: combinedRows;
	const kept = <Key extends keyof AgentTimelinePageV1>(key: Key) =>
		sameAsSent(current[key], delta[key]) ? current[key] : delta[key];
	return {
		...delta,
		...omittedTogether(current, delta),
		liveText: kept("liveText"),
		binding: kept("binding"),
		pendingRequests: kept("pendingRequests"),
		activeTurn: kept("activeTurn"),
		latestFailure: kept("latestFailure"),
		recovery: kept("recovery"),
		goal: kept("goal"),
		...(delta.queuedInputs ? { queuedInputs: kept("queuedInputs") } : {}),
		finalCursor: kept("finalCursor"),
		rows,
		hasMore:
			current.hasMore ||
			(maximumRows !== undefined && combinedRows.length > maximumRows),
	};
}
