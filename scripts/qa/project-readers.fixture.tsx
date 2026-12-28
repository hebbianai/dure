// Render the same desktop requests as Settings and the Work Team tab.
import { createRoot } from "react-dom/client";
import { ProjectReaderSection } from "@/components/settings/ProjectReaderSection";
import { WorkSideTeam } from "@/components/work/WorkSideTeam";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import { exposeQaHarnessGlobals } from "@/lib/qa/qaHarnessGlobals";
import { useStore } from "@/store";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import type { Agent } from "@/types";
import "@/index.css";

const scene = new URLSearchParams(location.search).get("scene") ?? "settings-en";
const lang = scene.endsWith("-ko") ? "ko" : "en";
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;
exposeQaHarnessGlobals(window, useStore, undefined);

const projects = ["Storefront", "Payments", "Accounts", "Warehouse"].map((name) => ({
	id: name.toLowerCase(), name, path: "/work/" + name.toLowerCase(), kind: "local" as const, isRepo: true,
}));
function agent(name: string, lead?: Agent): Agent {
	const id = name.toLowerCase();
	return {
		id, name: id, displayName: name, provider: "codex", projectId: "payments",
		worktreePath: "/work/payments/" + id, branch: "agent/" + id, sessionKind: "pty", sessionId: id,
		runtimeBinding: {
			schemaVersion: 1, runtime: "hmux_managed_v1", source: "local", hostId: "local",
			backendProfileId: "local", workspaceId: "work", sessionId: id,
		},
		...(lead && { runParent: { agentId: lead.id } }),
	};
}
const lead = agent("Orbit");
const reviews = [
	["Wren", "Explain declined cards", "waiting", "7ac412e"],
	["Ash", "Retry a failed refund", "yes", "6ae32d9"],
	["Pine", "Index payment dates", "yes", "29d80b1"],
	["Moss", "Move old payments to the archive", "not-yet", "db198f2"],
].map(([name, note, state, sha], i) => ({
	worker: agent(name, lead), note, number: 42 + i, url: "https://github.com/example/payments/pull/" + (42 + i),
	review: {
		reader: "Finch", state, head: sha.padEnd(40, "0"),
		reason: state === "not-yet" ? "the migration drops old payments. Copy them to the archive before dropping the table, then check that the totals match." : "",
	},
}));
const agents = [lead, agent("Finch"), ...reviews.map(({ worker }) => worker)];
useStore.setState({ projects, agents });

const bridge = (window as unknown as {
	__TAURI_INTERNALS__: { invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown> };
}).__TAURI_INTERNALS__;
const canned = bridge.invoke.bind(bridge);
const answer = (result: object) => ({
	schemaVersion: 1, backendId: "dure-local", backendGeneration: "backend-1",
	routeAuthority: testDureBackendRouteAuthority("dure-local", "backend-1"),
	result: { schemaVersion: 1, ...result },
});
const choices = new Map([["payments", "finch"], ["accounts", "lark"], ["warehouse", "finch"]]);
bridge.invoke = async (cmd, args) => {
	if (cmd === "agent_pull_request") {
		const match = reviews.find(({ worker }) => worker.branch === args?.branch);
		return match ? { kind: "open", number: match.number, title: match.note, state: "OPEN", url: match.url } : { kind: "none" };
	}
	if (cmd !== "dure_backend_request") return canned(cmd, args);
	const body = args?.body as Record<string, string>;
	switch (args?.operation) {
		case "projects.resolve":
			return answer({ project: projects.find(({ path }) => path === body.path), root: body.path });
		case "projects.reader": {
			const { projectId } = body;
			if (body.off) choices.delete(projectId);
			if (body.readerId) choices.set(projectId, body.readerId);
			const readerId = choices.get(projectId) ?? null;
			const ended = readerId === "lark";
			return answer({
				projectId, readerId, ended, unavailable: null,
				reader: ended ? "Lark" : agents.find(({ id }) => id === readerId)?.displayName ?? null,
				paths: projectId === "warehouse"
					? Array.from({ length: 12 }, (_, i) => `/services/inventory/fulfillment/region-${i + 1}/migrations/stock-adjustments/*.sql`)
					: ["all files (no CODEOWNERS)"],
				question: readerId === "finch" ? { number: 42, sinceMs: new Date().setHours(14, 5, 0, 0) - (projectId === "warehouse" ? 86_400_000 : 0), waiting: 3 } : null,
			});
		}
		case "work_claim.list":
			return answer({ complete: true, claims: reviews.map(({ worker, note }, i) => ({
				schemaVersion: 1, claimedAtMs: 1, updatedAtMs: Date.now() - i * 60000,
				claim: { repository: "/work/payments/.git", holder: worker.id, branch: worker.branch, sessionId: worker.sessionId, note, paths: [] },
			})) });
		case "agent_spawn.list":
			return answer({ runs: reviews.filter(({ worker }) => worker.id === body.selector).map(({ worker, number, url, review }) => ({
				operationId: "run-" + worker.id, agentId: worker.id, pullRequests: [{ state: "opened", number, url, review }],
			})) });
	}
	return canned(cmd, args);
};

createRoot(document.getElementById("root")!).render(
	scene.startsWith("team") ? <div className="flex h-screen flex-col"><WorkSideTeam agent={lead} /></div>
		: <div className="px-6 py-4"><ProjectReaderSection /></div>,
);
