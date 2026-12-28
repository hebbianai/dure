// The agent's own menu alongside the Team tab of its lead.
import { createRoot } from "react-dom/client";
import { AgentContextMenu } from "@/components/agents/AgentContextMenu";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkSide } from "@/components/work/WorkSide";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { currentTauriInvokeHost } from "@/qa/workspacePerformance/idleActivity";
import { useStore } from "@/store";
import type { Agent, Project } from "@/types";
import "@/index.css";

const scene = new URLSearchParams(location.search).get("scene") ?? "en-wide-off";
const language = scene.startsWith("ko") ? "ko" : "en";
await ensureLangLoaded(language);
setLang(language);
document.documentElement.lang = language;

const project: Project = { id: "aurora", name: "Aurora", path: "/aurora", kind: "local", isRepo: true };
function agent(id: string, name: string, lead?: Agent): Agent {
	const sessionId = `session-${id}`;
	return {
		id, name, nameSupplied: true, projectId: project.id, provider: "codex",
		branch: `agent/${id}`, worktreePath: `/aurora/${id}`, sessionKind: "pty", sessionId,
		runParent: lead && { agentId: lead.id },
		canonicalSpawn: { schemaVersion: 1, backendProfileId: "local", operationId: `spawn-${id}` },
		runtimeBinding: {
			schemaVersion: 1, runtime: "hmux_managed_v1", source: "local", hostId: "local",
			sessionId, workspaceId: `workspace-${id}`, createIdempotencyKey: `create-${id}`,
		},
	};
}
const lead = agent("cedar", "Cedar");
const orbit = agent("orbit", "Orbit", lead);
const workers = [orbit, agent("finch", "Finch", lead), agent("spruce", "Spruce", lead)];
const runs = workers.map((worker, i) => ({
	agentId: worker.id, operationId: worker.canonicalSpawn!.operationId,
	branch: worker.branch, number: 12 + i, url: `https://github.com/aurora-labs/starlake/pull/${12 + i}`,
	state: i === 2 ? "merged" : "opened",
	checks: i === 1 ? undefined : { state: "failed", headCommit: "a".repeat(40), atMs: 123 },
}));
const now = new Date().setHours(14, 32, 0, 0);
const claims = workers.map((worker, i) => ({
	schemaVersion: 1, claimedAtMs: now - 3600_000, updatedAtMs: now - i * 60_000,
	claim: {
		repository: "/aurora/.git", holder: worker.name, sessionId: worker.sessionId, branch: worker.branch,
		note: ["Moonrise", "Sunbeam", "Daybreak"][i], paths: [],
	},
}));
const backend = { id: "aurora", generation: "first" };
function answer(result: object) {
	return {
		schemaVersion: 1, backendId: backend.id, backendGeneration: backend.generation,
		routeAuthority: {
			schemaVersion: 1, profileId: "local", revision: `sha256:${"a".repeat(64)}`,
			backend, target: { source: "local", hostId: "local" },
		},
		result: { schemaVersion: 1, ...result },
	};
}

const bridge = currentTauriInvokeHost()!;
const canned = bridge.invoke.bind(bridge);
bridge.invoke = async (command, input) => {
	const args = input as { operation?: string; branch?: string; body?: { selector?: string } } | undefined;
	if (command === "agent_pull_request") {
		const pr = runs.find((run) => run.branch === args?.branch);
		return pr ? { kind: "open", url: pr.url, number: pr.number, title: "Aurora", state: pr.state === "merged" ? "MERGED" : "OPEN" } : { kind: "none" };
	}
	if (command === "dure_backend_request") {
		switch (args?.operation) {
			case "work_claim.list": return answer({ complete: true, claims });
			case "agent_spawn.list": return answer({
				runs: runs.filter((run) => run.agentId === args.body?.selector).map(({ agentId, operationId, branch: _, ...pr }) =>
					({ agentId, operationId, pullRequests: [pr] })),
			});
			case "agent_runtime.keep_awake.get": return answer({ agentId: orbit.id, keepAwake: false });
			case "agent_runtime.follow_checks.get": return answer({ agentId: orbit.id, followChecks: scene.endsWith("-on") });
			case "agent_spawn.status": {
				const operationId = runs[0].operationId;
				const workspaceId = "workspace-orbit";
				return answer({ receipt: {
					schemaVersion: 1, operationId,
					plan: {
						operationId, workspaceId, agentId: orbit.id, authority: { backendId: backend.id, projectId: project.id },
						launch: { interactionProfile: "structured_protocol" },
						request: { agentName: orbit.name, providerId: orbit.provider,
							worktree: { kind: "dedicated", branch: orbit.branch, base_commit_sha: "b".repeat(40) } },
					},
					completed: [{ stage: "worktree", attempt: 1, evidence: {
						stage: "worktree", workspace_id: workspaceId, disposition: "created_dure_owned",
						lease: { lease_id: `workspace-lease:${workspaceId}`, retirement_id: `workspace-retire:${workspaceId}`, directory_name: orbit.id },
					} }],
				} });
			}
		}
	}
	return canned(command, args);
};
useStore.setState({ projects: [project], agents: [lead, ...workers] });
useWorkSideStore.getState().setWidth(lead.id, scene.includes("narrow") ? 304 : 448);

createRoot(document.getElementById("root")!).render(
	<TooltipProvider>
		<div className="flex h-screen">
			<div className="flex-1 p-6">
				<AgentContextMenu agent={orbit} dropdown presentFork={() => {}}>
					<button
						type="button"
						className="rounded-md bg-glass-tint-selected px-3 py-1 text-xs"
						ref={(button) => {
							if (button) requestAnimationFrame(() => button.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0 })));
						}}
					>
						{orbit.name}
					</button>
				</AgentContextMenu>
			</div>
			<WorkSide agent={lead} rowKey={lead.id} tab="team" onSelectTab={() => {}} onClose={() => {}} />
		</div>
	</TooltipProvider>,
);
