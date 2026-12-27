/** A durable request keeps this identity until its outcome is known. The
 * backend knows a person's start by the prefix (`made_by_new` in
 * agent_start.rs). */
export function newActionId(): string {
	const random =
		typeof crypto !== "undefined" && "randomUUID" in crypto
			? crypto.randomUUID()
			: `${Date.now()}-${Math.random().toString(36).slice(2)}`;
	return `press-${random}`;
}
