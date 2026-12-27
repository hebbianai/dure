import type { CompactionV1 } from "@/lib/ipc/dureCompaction";
import { currentLang, sentences, t } from "@/lib/i18n";
import { workedDurationIn } from "@/lib/ui/compactDuration";
import type { AgentChangeListener } from "./agentChangeWatch";

export const SHORT_COMPACT =
	"/compact Summarize briefly: the goal, decisions made, open tasks and files changed. Leave out the history, tool output and finished steps. Don't carry an earlier summary forward in full.";

export function compactionDuration(seconds: number) {
	const lang = currentLang();
	const duration = workedDurationIn(lang, seconds * 1000);
	return (
		lang === "en" ? duration.replace(/ hrs?\b/, " h") : duration
	).replaceAll(" ", "\u00a0");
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
	const lead =
		fact.line === "messages"
			? t("agents.compaction.messages", { count: fact.messageCount ?? 0 })
			: t(
					fact.long ? "agents.compaction.oftenLong" : "agents.compaction.often",
					{
						n: fact.compactionCount ?? 0,
						duration: compactionDuration(fact.figureSeconds),
					},
				);
	return fact.toldAgent ? sentences([lead, t("agents.compaction.told")]) : lead;
}

export function loadSenders(
	fact: CompactionV1,
	place: "tooltip" | "about" = "tooltip",
) {
	const { senders, messageCount: count } = fact;
	if (!senders || !count) return;
	// Older backends included unregistered senders by that literal name.
	const known = senders.filter((sender) => sender.name !== "unregistered");
	const unidentified =
		count - known.reduce((sum, sender) => sum + sender.count, 0);
	const parts = known.slice(0, 2).map((sender) =>
		sender.name === undefined
			? t("agents.compaction.you", { count: sender.count })
			: t("agents.compaction.named", {
					name: sender.name,
					count: sender.count,
				}),
	);
	const rest = known.slice(2);
	const remaining = rest.reduce((sum, sender) => sum + sender.count, 0);
	if (unidentified > 0) {
		parts.push(
			t("agents.compaction.fromOthers", { count: unidentified + remaining }),
		);
	} else if (rest.length) {
		const includesPerson = rest.some((sender) => sender.name === undefined);
		parts.push(
			t(
				rest.length === 1
					? includesPerson
						? "agents.compaction.you"
						: "agents.compaction.other"
					: includesPerson
						? "agents.compaction.otherSenders"
						: "agents.compaction.others",
				{
					count: remaining,
					k: rest.length,
				},
			),
		);
	}
	const [a, b, c] = parts;
	if (!a) return;
	const sources = c
		? t("agents.compaction.three")
		: b
			? t("agents.compaction.two")
			: "{a}";
	const template =
		place === "about"
			? sources
			: fact.line === "messages"
				? t("agents.compaction.sources", { sources })
				: t(
						count === 1
							? "agents.compaction.receivedOnce"
							: "agents.compaction.received",
						{ count, sources },
					);

	// Keep each sender with its count and the comma after it. Split the
	// translation before inserting names so punctuation or braces in a name are
	// always literal.
	return template.split(/(\{[abc]\}[^\s{]*)/).map((part) => {
		const slot = part.slice(0, 3);
		const value =
			slot === "{a}" ? a : slot === "{b}" ? b : slot === "{c}" ? c : undefined;
		return value ? { slot, text: value + part.slice(3) } : { text: part };
	});
}
