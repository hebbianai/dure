import type { AgentLoadV1 } from "@/lib/ipc/dureAgentLoad";
import { currentLang, sentences, t } from "@/lib/i18n";
import { workedDurationIn } from "@/lib/ui/compactDuration";
import type { AgentChangeListener } from "./agentChangeWatch";

const SHORT_COMPACT =
	"/compact Summarize briefly: the goal, decisions made, open tasks and files changed. Leave out the history, tool output and finished steps. Don't carry an earlier summary forward in full.";

export function compactionDuration(seconds: number) {
	const lang = currentLang();
	const duration = workedDurationIn(lang, seconds * 1000);
	return (lang === "en" ? duration.replace(/ hrs?\b/, " h") : duration).replace(
		/ /g,
		"\u00a0",
	);
}

// Reuse the backend's runtime change feed, including its reconnect resync.
const readers = new Set<AgentChangeListener>();
export function onAgentLoadChange(listener: AgentChangeListener) {
	readers.add(listener);
	return () => {
		readers.delete(listener);
	};
}
export const refreshAgentLoad: AgentChangeListener = (profile, ids) => {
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

export function loadSentence(fact: AgentLoadV1) {
	const lead =
		fact.line === "messages"
			? t("agents.compaction.messages", { count: fact.messageCount ?? 0 })
			: t(
					fact.long ? "agents.compaction.oftenLong" : "agents.compaction.often",
					{
						n: fact.compactionCount ?? 0,
						duration: compactionDuration(fact.heldUpSeconds),
					},
				);
	return fact.toldAgent ? sentences([lead, t("agents.compaction.told")]) : lead;
}

function senderGroups(fact: AgentLoadV1, limit: number, terminal: boolean) {
	const { senders, messageCount: count } = fact;
	// An older backend may omit the breakdown. An empty list with a
	// positive total means none of those deliveries identified the sender.
	if (!senders || !count) return;
	const known = [...senders].sort((a, b) => b.count - a.count);
	const top = known.slice(0, limit);
	const rest = known.slice(limit);
	// Unlabelled terminal prompts may be the person's own typing. Only
	// group known senders there. A Chat also counts unregistered deliveries.
	const grouped = rest.reduce((sum, sender) => sum + sender.count, 0);
	const remaining = terminal
		? grouped
		: count - top.reduce((sum, sender) => sum + sender.count, 0);
	const unidentified = remaining > grouped;
	return { count, top, rest, remaining, unidentified };
}

export function loadSenderRows(fact: AgentLoadV1, terminal = false) {
	const groups = senderGroups(fact, 3, terminal);
	if (!groups) return [];
	const { top, rest, remaining, unidentified } = groups;
	const rows = top.map(({ kind, name, count }) => ({
		label: kind === "person" ? t("team.personal.you") : name,
		count,
	}));
	if (remaining > 0) {
		const label = unidentified
			? t("agents.compaction.othersUnknown")
			: rest.length === 1
				? t("agents.compaction.oneOtherLabel")
				: t("agents.compaction.othersLabel", { count: rest.length });
		rows.push({ label, count: remaining });
	}
	return rows;
}

export function loadSenders(fact: AgentLoadV1, terminal = false) {
	const groups = senderGroups(fact, 2, terminal);
	if (!groups) return;
	const { count, top, rest, remaining, unidentified } = groups;
	const parts = top.map((sender) =>
		sender.kind === "person"
			? t("agents.compaction.you", { count: sender.count })
			: t("agents.compaction.named", {
					name: sender.name,
					count: sender.count,
				}),
	);
	if (unidentified) {
		parts.push(t("agents.compaction.fromOthers", { count: remaining }));
	} else if (rest.length) {
		const includesPerson = rest.some((sender) => sender.kind === "person");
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
		fact.line === "messages"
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
