/** The backend's refusal of a message for a cloud agent, as it crosses the
 * desktop's boundary (`refusal_for` in dure-app's cloud_task/later.rs): its
 * findings with their lines, and each kind once. Its own message must never
 * be shown, so this one says so. */
export function privateDetailRefusal(kinds: readonly string[] = ["email"]) {
	return {
		code: "cloud_task_private",
		message: "The backend's own words",
		details: {
			disposition: "terminal",
			findings: kinds.map((kind, at) => ({ kind, line: at + 1 })),
			private_kinds: [...new Set(kinds)],
		},
	};
}
