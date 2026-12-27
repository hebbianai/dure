/** A durable request keeps this identity until its outcome is known. */
export function newActionId(): string {
	const random =
		typeof crypto !== "undefined" && "randomUUID" in crypto
			? crypto.randomUUID()
			: `${Date.now()}-${Math.random().toString(36).slice(2)}`;
	return `press-${random}`;
}
