/** Pin Terminal only when the user chose Terminal for new agents.
 * Otherwise the backend selects Chat for supported launches and
 * Terminal for the others (no structured runtime for the provider or
 * platform, or a setup command). This never changes an existing pane. */
export function agentSpawnInteractionPreference(prefs?: {
	defaultAgentPane?: unknown;
}): "native_cli" | undefined {
	return prefs?.defaultAgentPane === "terminal" ? "native_cli" : undefined;
}
