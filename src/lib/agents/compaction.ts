import { currentLang } from "@/lib/i18n";
import { workedDurationIn } from "@/lib/ui/compactDuration";
import type { AgentChangeListener } from "./agentChangeWatch";

export const SHORT_COMPACT =
	"/compact Summarize briefly: the goal, decisions made, open tasks and files changed. Leave out the history, tool output and finished steps. Don't carry an earlier summary forward in full.";

export function compactionDuration(seconds: number) {
	const lang = currentLang();
	const duration = workedDurationIn(lang, seconds * 1000);
	return lang === "en" ? duration.replace(/ hrs?\b/, " h") : duration;
}

// Reuse the backend's runtime change feed, including its reconnect resync.
const readers = new Set<AgentChangeListener>();
export function onCompactionChange(listener: AgentChangeListener) {
	readers.add(listener);
	return () => {
		readers.delete(listener);
	};
}
export const refreshCompactions: AgentChangeListener = (profile, ids) => {
	for (const listener of readers) listener(profile, ids);
};

// Claude accepts /compact <instructions> in both Chat and its terminal.
// Codex's /compact takes no instructions. Pi records no elapsed time.
const commands: ReadonlyMap<string, string> = new Map([
	["claude", SHORT_COMPACT],
]);
export function shortCompactCommand(provider?: string) {
	return provider ? commands.get(provider) : undefined;
}
