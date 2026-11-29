/** The prompts a provider can be stopped at that only a person can answer,
 * keeping it from running any turn: its sign-in, missing or expired. */
const STARTUP_GATES = ["login"] as const;

export type AgentStartupGate = (typeof STARTUP_GATES)[number];

const GATES: ReadonlySet<string> = new Set<string>(STARTUP_GATES);

/** The gate a running provider is stopped at, as one Host record says. It
 * rides only beside a running input request, and anything else is absent, so
 * a newer Host's gate never invalidates the Host's semantic state. The
 * desktop and the phone read records with it. */
export function parseStartupGate(
	runtime: Readonly<Record<string, unknown>>,
): AgentStartupGate | undefined {
	return runtime.lifecycle === "running" &&
		runtime.attention === "input_required" &&
		typeof runtime.startupGate === "string" &&
		GATES.has(runtime.startupGate)
		? (runtime.startupGate as AgentStartupGate)
		: undefined;
}
