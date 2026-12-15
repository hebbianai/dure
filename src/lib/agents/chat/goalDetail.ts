/** The copy for the stops a goal's detail names that a person acts on: the
 * person declined a request, and only they can resume the goal. */
const STOP_KEYS: ReadonlyMap<string, string> = new Map([
	["permission_declined", "agents.goal.detail.permissionDeclined"],
	["question_declined", "agents.goal.detail.questionDeclined"],
]);

/** A code the backend writes as a goal's detail: a snake_case identifier,
 * perhaps followed by what it names (`tool_canceled: Bash`). */
const CODE = /^[a-z][a-z0-9]*(?:_[a-z0-9]+)+(?::.*)?$/su;

export type GoalDetailLine = { key: string } | { text: string };

/** What a goal's detail line says: a stop the person acts on, as a copy key;
 * a detail a person or an agent wrote, as written; nothing for any other
 * code, which would show an identifier rather than a reason. */
export function goalDetailLine(
	detail: string | null | undefined,
): GoalDetailLine | undefined {
	if (!detail) return undefined;
	const key = STOP_KEYS.get(detail);
	if (key) return { key };
	return CODE.test(detail) ? undefined : { text: detail };
}
