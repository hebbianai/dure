// Search over what was said in agent conversations (#3270): the real Work list
// and conversation over scripted backends, this computer's and servers', that
// answer `hub_personal`. `?scene=` picks what the person typed: `many`,
// `few` and `none` say how much it finds, `missed` adds a server that is
// away and one from before search, and `opened` picks an old message.
// Of two Fixers, `unlisted` leaves one in the app and `same-day` neither.
import { useEffect } from "react";
import { createRoot } from "react-dom/client";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkConversationList } from "@/components/work/WorkConversationList";
import { WorkMain } from "@/components/work/WorkMain";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import { exposeQaHarnessGlobals } from "@/lib/qa/qaHarnessGlobals";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useStore } from "@/store";
import type { Agent, Project } from "@/types";
import "@/index.css";

const view = new URLSearchParams(location.search).get("scene") ?? "many";
const scene = view.replace(/-ko$/, "");
const namesakes = scene === "unlisted" || scene === "same-day";
const lang = view.endsWith("-ko") ? "ko" : "en";
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;
exposeQaHarnessGlobals(window, useStore, undefined);

const NOW = Date.now();
const HOUR = 3_600_000;
const FEATURES = ["kept_notices.v1", "conversations.recent.v1", "search.v1"];

const project = (id: string, name: string): Project => ({ id, name, kind: "local", path: `/Users/dev/${name}`, isRepo: true });
const agent = (id: string, displayName: string, projectId: string): Agent => ({
	id,
	name: id,
	displayName,
	provider: id === "docs" ? "codex" : "claude",
	projectId,
	sessionId: `session-${id}`,
	sessionKind: "pty",
	worktreePath: `/Users/dev/.worktrees/${id}`,
	branch: `agent/${id}`,
});
await useStore.persist.rehydrate();
// The project is no longer in the list either, so both matches name only the computer.
const fixers = [agent("fixer", "Fixer", "shop"), agent("fixer-2", "Fixer", "shop")];
useStore.setState({
	projects: namesakes ? [] : [project("shop", "shop"), project("site", "website")],
	agents: namesakes
		? fixers.slice(0, scene === "unlisted" ? 1 : 0)
		: [agent("pool", "Fix connection pool", "shop"), ...fixers, agent("docs", "Docs site", "site")],
});

/** What was said with each agent of each backend, oldest first; odd ones are
 * the person's. */
const SAID: Record<string, Record<string, readonly string[]>> = {
	local: {
		pool: [
			"The nightly job fails with ECONNREFUSED on port 5432. Can you find out why?",
			"Found it: the **connection pool** closes idle clients after 30 seconds, and the job waits 45 seconds between batches.\n\nI raised the idle limit to 2 minutes and added a test that waits past it.",
			"Good. Does the web server use the same pool?",
			"No, it has its own with 20 clients. Nothing changes there.",
			...Array.from({ length: 24 }, (_, index) =>
				index % 2 ? `Step ${(index + 1) / 2} is done and its checks pass.` : `Go on with step ${index / 2 + 1}.`,
			),
		],
		fixer: ["Why is checkout slow?", "Each request opened a new connection. It takes one from the pool now."],
		"fixer-2": ["Look at the flaky pool test", "The pool test waited for a fixed time. It waits for the event now."],
		docs: ["Publish the new help pages", "Published. The page on the connection pool links to the settings."],
	},
	"ssh-build": { nightly: ["Check the nightly build", "The build is green. The database pool ran out of clients once, at 03:12."] },
	"ssh-attic": {},
	"ssh-old": { archive: ["Pack the logs", "Packed."] },
};
const NAMES: Record<string, string> = { nightly: "Nightly build", archive: "Archive" };
if (namesakes) {
	SAID.local = {
		fixer: ["Check the checkout timeout.", "I fixed the retry loop."],
		"fixer-2": ["Check the database timeout.", "The pool now releases idle connections."],
	};
	NAMES.fixer = NAMES["fixer-2"] = "Fixer";
}
const lastAt = (id: string) => namesakes
	? new Date(2025, 11, 24, id === "fixer" ? 9 : 15, 40).getTime()
	: NOW - 5 * HOUR;
const said = (profile: string, id: string) =>
	(SAID[profile]?.[id] ?? []).map((body, index, all) => ({
		id: `${id}-${index + 1}`,
		conversation: `dm-${id}`,
		seq: index + 1,
		author: index % 2 ? `prn-${id}` : "prn-me",
		body,
		mentions: [],
		clientId: `c-${id}-${index + 1}`,
		createdAtMs: lastAt(id) - (all.length - index - 1) * 5 * HOUR,
	}));

type Query = { read: string; conversation?: string; text?: string; limit: number; range?: "latest" | { before?: number; after?: number } };
function answer(profile: string, query: Query): unknown {
	const ids = Object.keys(SAID[profile] ?? {});
	switch (query.read) {
		case "recent":
			return {
				items: ids.map((id) => {
					const all = said(profile, id);
					const last = all[all.length - 1];
					return {
						conversation: `dm-${id}`,
						kind: "dm",
						with: [{ principal: `prn-${id}`, kind: "agent", agentId: id, name: NAMES[id] ?? id, provider: "claude" }],
						newest: { seq: last.seq, atMs: last.createdAtMs, author: last.author, text: last.body, files: 0 },
						unread: 0,
						lastReadSeq: last.seq,
					};
				}),
			};
		case "search": {
			const words = (query.text ?? "").toLowerCase().split(/\s+/);
			const hits = ids.flatMap((id) => said(profile, id)).filter(({ body }) => words.every((word) => body.toLowerCase().includes(word)));
			return { hits, complete: true };
		}
		case "conversations":
			return {
				items: ids.map((id) => ({
					conversation: { id: `dm-${id}`, kind: "dm", visibility: "private", parties: ["prn-me", `prn-${id}`], lastSeq: said(profile, id).length },
					lastReadSeq: said(profile, id).length,
					unread: 0,
					mentions: 0,
				})),
			};
		case "timeline": {
			const range = typeof query.range === "object" ? query.range : {};
			const all = said(profile, (query.conversation ?? "").slice(3)).filter(
				({ seq }) => seq < (range.before ?? Number.POSITIVE_INFINITY) && seq > (range.after ?? 0),
			);
			// Short pages: an old message is read for, a page after a page.
			return { messages: all.slice(-10), more: all.length > 10 };
		}
		default:
			return ["message.post"];
	}
}

const bridge = (window as unknown as { __TAURI_INTERNALS__: { invoke(cmd: string, args?: unknown): Promise<unknown> } }).__TAURI_INTERNALS__;
const canned = bridge.invoke.bind(bridge);
bridge.invoke = async (cmd, args) => {
	if (cmd !== "hub_personal") return canned(cmd, args);
	const { backend, operation, body } = args as { backend: { profile: string }; operation: string; body: { query: Query; cursor?: string } };
	if (backend.profile === "ssh-attic") throw { code: "team_unreachable" };
	switch (operation) {
		case "status":
			return {
				schemaVersion: 1,
				personal: {
					on: true,
					organizationId: `org-${backend.profile}`,
					person: "prn-me",
					features: backend.profile === "ssh-old" ? FEATURES.slice(0, 2) : FEATURES,
				},
			};
		case "watch":
			if (body.cursor) return new Promise(() => {});
			return { schemaVersion: 1, answer: { answer: "watched", with: { gap: true, events: [], cursor: "k1" } } };
		case "agents":
			return { schemaVersion: 1, agents: Object.keys(SAID[backend.profile] ?? {}).map((id) => ({ agentId: id, principal: `prn-${id}` })) };
		case "query": {
			const answers: Record<string, string> = { search: "found", timeline: "messages" };
			return { schemaVersion: 1, answer: { answer: answers[body.query.read] ?? body.query.read, with: answer(backend.profile, body.query) } };
		}
		default:
			return { schemaVersion: 1, reply: { reply: "done" } };
	}
};
directConversations().setSources([
	{ profile: "local" },
	{ profile: "ssh-build", server: "Build server" },
	...(scene === "missed" ? [{ profile: "ssh-attic", server: "Attic" }, { profile: "ssh-old", server: "Old server" }] : []),
]);

const TYPED: Record<string, string> = { many: "pool", few: "nightly", none: "kubernetes", missed: "econnrefused", opened: "econnrefused" };
useWorkConversationStore.setState({ query: namesakes ? "timeout" : TYPED[scene] ?? "pool" });

function WorkSearchFixture() {
	useEffect(() => {
		if (scene !== "opened") return;
		const timer = setInterval(() => {
			const hit = document.querySelector<HTMLElement>('[data-slot="work-message-match"]');
			if (!hit) return;
			clearInterval(timer);
			hit.click();
		}, 40);
		return () => clearInterval(timer);
	}, []);
	return (
		<TooltipProvider>
			<div className="flex h-screen w-screen gap-2 bg-background p-2">
				<div className="flex shrink-0 bg-sidebar" style={{ width: 300 }}>
					<WorkConversationList className="flex-1" />
				</div>
				<div className="relative min-w-0 flex-1">
					<WorkMain />
				</div>
			</div>
		</TooltipProvider>
	);
}

const root = document.getElementById("root");
if (root) createRoot(root).render(<WorkSearchFixture />);
