import type { CompactionV1 } from "@/lib/ipc/dureCompaction";
import { currentLang, t } from "@/lib/i18n";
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

export function loadSentence(fact: CompactionV1) {
	const reason = t(
		fact.toldAgent ? "agents.compaction.told" : "agents.compaction.load",
	);
	if (fact.line === "messages")
		return t("agents.compaction.messages", {
			count: fact.messageCount ?? 0,
			reason,
		});
	return t(
		fact.long ? "agents.compaction.oftenLong" : "agents.compaction.often",
		{
			n: fact.compactionCount ?? 0,
			duration: compactionDuration(fact.figureSeconds),
			reason,
		},
	);
}

export function loadSenders(fact: CompactionV1) {
	const { senders, messageCount: count } = fact;
	if (!senders?.length || !count) return;
	const [a, b] = senders.slice(0, 2).map((sender) =>
		sender.name === undefined
			? t("agents.compaction.you", { count: sender.count })
			: t("agents.compaction.named", {
					name: sender.name,
					count: sender.count,
				}),
	);
	if (!a) return;
	const rest = senders.slice(2);
	let sources = a;
	if (b && rest.length) {
		const includesPerson = rest.some((sender) => sender.name === undefined);
		const c = t(
			rest.length === 1
				? includesPerson
					? "agents.compaction.you"
					: "agents.compaction.other"
				: includesPerson
					? "agents.compaction.otherSenders"
					: "agents.compaction.others",
			{
				count: rest.reduce((sum, sender) => sum + sender.count, 0),
				k: rest.length,
			},
		);
		sources = t("agents.compaction.three", { a, b, c });
	} else if (b) sources = t("agents.compaction.two", { a, b });
	if (fact.line === "messages")
		return t("agents.compaction.sources", { sources });
	return t(
		count === 1
			? "agents.compaction.receivedOnce"
			: "agents.compaction.received",
		{ count, sources },
	);
}
