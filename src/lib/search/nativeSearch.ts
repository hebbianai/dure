import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { AppCommandRequest } from "@/lib/commands/appCommands";
import type { RepositoryLocation } from "@/lib/scm/repositoryLocation";

const NATIVE_SEARCH_KINDS = [
	"agent",
	"session",
	"worktree",
	"file",
	"command",
	"repository",
	"message",
] as const;

export type NativeSearchKind = (typeof NATIVE_SEARCH_KINDS)[number];

export interface NativeSearchMessageMeta {
	readonly role: "user" | "assistant";
	readonly excerpt: string;
	readonly exactPhrase: boolean;
	readonly query: string;
	readonly agentName: string;
	/** Shown when more than one agent shares `agentName` so each stays distinct. */
	readonly disambiguator?: string;
	readonly projectName: string;
	readonly computerName: string;
	readonly createdAtMs: number;
	/** Small monotonic tie-breaker from newest-first ordering across backends. */
	readonly recencyRank: number;
}

type NativeSearchAction =
	| {
			type: "focus-panel";
			desktopId: string;
			panelId: string;
	  }
	| {
			type: "open-agent";
			agentId: string;
			desktopId: string;
	  }
	| {
			type: "open-chat-message";
			backendProfileId: string;
			agentId: string;
			interactionSessionId: string;
			timelineEpoch: string;
			sequence: number;
			itemId: string;
	  }
	| {
			type: "open-worktree";
			path: string;
			source: "local" | "ssh";
			hostId?: string;
	  }
	| {
			type: "open-file";
			path: string;
			source: "local" | "ssh";
			hostId?: string;
	  }
	| {
			type: "open-repository";
			repository: RepositoryLocation;
	  }
	| {
			type: "copy-command";
			command: string;
	  }
	| ({ type: "app-command" } & AppCommandRequest)
	| {
			/** Listed so it can be found; selecting it does nothing. */
			type: "unavailable";
	  };

export interface NativeSearchItem {
	id: string;
	kind: NativeSearchKind;
	title: string;
	detail?: string;
	keywords?: readonly string[];
	/** The agent display state its status chip shows, drawn with the shared
	 * status mark and named by it. */
	status?: AgentDisplayState;
	/** Key-cap sequences, in the Shortcuts page's notation. */
	shortcut?: readonly (readonly string[])[];
	/** Rich presentation facts for a retained Chat message hit. */
	messageMeta?: NativeSearchMessageMeta;
	action: NativeSearchAction;
}

export interface NativeSearchQuery {
	text: string;
	kinds: ReadonlySet<NativeSearchKind>;
	prefix?: "@" | "/" | ">" | "#" | "?";
}

const ALL_KINDS = new Set<NativeSearchKind>(NATIVE_SEARCH_KINDS);
const PREFIX_KINDS: Record<
	NonNullable<NativeSearchQuery["prefix"]>,
	NativeSearchKind[]
> = {
	"@": ["agent", "session"],
	"/": ["file"],
	">": ["command"],
	"#": ["worktree", "repository"],
	"?": ["message"],
};

const KIND_ORDER: Record<NativeSearchKind, number> = {
	agent: 0,
	session: 1,
	worktree: 2,
	file: 3,
	command: 4,
	repository: 5,
	message: 6,
};

/** How far a live status lifts a result: what waits on the person first,
 * then work in progress, then what is merely open. */
const AGENT_STATUS_BOOST: Record<AgentDisplayState, number> = {
	blocked: 24,
	input: 24,
	signedOut: 24,
	error: 24,
	working: 20,
	waiting: 16,
	connecting: 12,
	unknown: 0,
	exited: 0,
};

function statusBoost(status: AgentDisplayState | undefined): number {
	return status ? AGENT_STATUS_BOOST[status] : 0;
}

function normalized(value: string): string {
	return value.normalize("NFKC").toLowerCase().trim();
}

export function parseNativeSearchQuery(raw: string): NativeSearchQuery {
	const trimmed = raw.trimStart();
	const prefix = trimmed[0] as NativeSearchQuery["prefix"];
	if (prefix && prefix in PREFIX_KINDS) {
		return {
			text: trimmed.slice(1).trim(),
			kinds: new Set(PREFIX_KINDS[prefix]),
			prefix,
		};
	}
	return { text: trimmed.trim(), kinds: new Set(ALL_KINDS) };
}

function subsequenceScore(haystack: string, needle: string): number | null {
	let cursor = 0;
	let first = -1;
	let previous = -1;
	let gaps = 0;
	for (const character of needle) {
		const index = haystack.indexOf(character, cursor);
		if (index < 0) return null;
		if (first < 0) first = index;
		if (previous >= 0) gaps += index - previous - 1;
		previous = index;
		cursor = index + 1;
	}
	return 260 - first * 3 - gaps * 2;
}

function fieldScore(haystack: string, needle: string): number | null {
	if (!needle) return 0;
	if (haystack === needle) return 1_000;
	if (haystack.startsWith(needle))
		return 820 - Math.min(80, haystack.length - needle.length);
	const wordIndex = haystack.search(
		new RegExp(
			`(?:^|[\\s/_.:@#-])${needle.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}`,
		),
	);
	if (wordIndex >= 0) return 680 - Math.min(120, wordIndex);
	const substringIndex = haystack.indexOf(needle);
	if (substringIndex >= 0) return 520 - Math.min(160, substringIndex);
	return subsequenceScore(haystack, needle);
}

function itemScore(item: NativeSearchItem, query: string): number | null {
	if (item.kind === "message" && item.messageMeta) {
		const normalizedQuery = normalized(query);
		if (!normalizedQuery) return null;
		if (normalized(item.messageMeta.query) !== normalizedQuery) return null;
		// Backend already verified every token in the full retained message;
		// rank exact phrase hits ahead of scattered-token hits, and newest first.
		const base = item.messageMeta.exactPhrase ? 760 : 620;
		const recency = Math.max(0, 60 - item.messageMeta.recencyRank * 0.5);
		return base + recency;
	}
	const title = normalized(item.title);
	const detail = normalized(item.detail ?? "");
	const keywords = normalized(item.keywords?.join(" ") ?? "");
	const tokens = normalized(query).split(/\s+/).filter(Boolean);
	let score = statusBoost(item.status);

	for (const token of tokens) {
		const candidates = [
			fieldScore(title, token),
			fieldScore(detail, token),
			fieldScore(keywords, token),
		];
		const best = Math.max(
			...candidates.map((candidate, index) =>
				candidate === null
					? Number.NEGATIVE_INFINITY
					: candidate * [1, 0.55, 0.45][index],
			),
		);
		if (!Number.isFinite(best)) return null;
		score += best;
	}
	return score;
}

export function rankNativeSearchItems(
	items: readonly NativeSearchItem[],
	rawQuery: string,
	limit = 60,
): NativeSearchItem[] {
	if (limit <= 0) return [];
	const query = parseNativeSearchQuery(rawQuery);
	return items
		.map((item, index) => ({
			item,
			index,
			score: query.kinds.has(item.kind) ? itemScore(item, query.text) : null,
		}))
		.filter(
			(
				candidate,
			): candidate is {
				item: NativeSearchItem;
				index: number;
				score: number;
			} => candidate.score !== null,
		)
		.sort(
			(left, right) =>
				right.score - left.score ||
				KIND_ORDER[left.item.kind] - KIND_ORDER[right.item.kind] ||
				Number(left.item.action.type === "unavailable") -
					Number(right.item.action.type === "unavailable") ||
				left.index - right.index,
		)
		.slice(0, limit)
		.map(({ item }) => item);
}
