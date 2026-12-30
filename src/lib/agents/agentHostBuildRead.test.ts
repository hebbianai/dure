import { beforeEach, describe, expect, it, vi } from "vitest";
import {
	readAgentHostBuilds,
	readAgentHostBuildsAtPass,
	readBackendHostBuilds,
	resetAgentHostBuildReadsForTest,
	useAgentHostBuildStore,
} from "@/lib/agents/agentHostBuildRead";
import {
	type AgentHostAsk,
	agentHostAsk,
	olderAgents,
} from "@/lib/agents/agentUpdate";
import type {
	DureBackendRequester,
	DureBackendResponse,
} from "@/lib/ipc/dureBackend";
import { agentPaneLocations } from "@/lib/workspace/layout/agentPaneLocations";
import {
	managedAgentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import { useStore } from "@/store";
import type { Agent } from "@/types";

const project = {
	id: "project-1",
	name: "repo",
	path: "/repo",
	kind: "local" as const,
	isRepo: true,
};
const INSTALLED = "0.2.153";

function agent(id: string, name: string, patch: Partial<Agent> = {}): Agent {
	return managedAgentFixture({
		id,
		name,
		projectId: project.id,
		sessionId: `session-${id}`,
		runtimeBinding: managedBindingFixture({
			sessionId: `session-${id}`,
			workspaceId: "workspace-1",
		}),
		...patch,
	});
}

/** A Hmux row as a backend's `sessions.list` words it, with what it says
 * beyond the four facts Update agents keeps. */
function row(
	sessionId: string,
	health: string,
	hostBuildVersion?: string,
	workspaceId = "workspace-1",
): Record<string, unknown> {
	return {
		schema_version: 1,
		session_id: sessionId,
		workspace_id: workspaceId,
		session_class: "managed",
		lifecycle: health === "exited" ? "exited" : "ready",
		provider_id: "claude",
		health,
		...(hostBuildVersion ? { host_build_version: hostBuildVersion } : {}),
		executionLocation: { cwd: "/private/work" },
		conversationIdentity: { conversationId: "conversation-secret" },
	};
}

/** A backend's `sessions.list` over `catalog`: the asked sessions first and
 * probed, then the rest unprobed, cut to 128 rows as a backend cuts it. */
function backend(catalog: Record<string, unknown>[]) {
	const bodies: Record<string, unknown>[] = [];
	const request: DureBackendRequester = async (operation, body) => {
		if (operation !== "sessions.list") throw new Error(operation);
		bodies.push(body);
		const asked = body.prioritized as {
			sessionId: string;
			workspaceId: string;
		}[];
		const first = asked.flatMap((one) =>
			catalog.filter(
				(entry) =>
					entry.session_id === one.sessionId &&
					entry.workspace_id === one.workspaceId,
			),
		);
		const rest = catalog
			.filter((entry) => !first.includes(entry))
			.map((entry) => ({ ...entry, health: "unprobed" }));
		const all = [...first, ...rest];
		const omittedCount = Math.max(0, all.length - 128);
		return {
			backend: { id: "backend-1", generation: "1" },
			routeAuthority: {},
			result: {
				schemaVersion: 1,
				complete: true,
				sessions: all.slice(0, 128),
				...(omittedCount > 0
					? { truncation: { items: true, omittedCount } }
					: {}),
			},
		} as unknown as DureBackendResponse;
	};
	return { request, bodies };
}

const asks = (agents: readonly Agent[]): AgentHostAsk[] =>
	agents.flatMap((one) => {
		const owner = agentHostAsk(one, project);
		return owner ? [owner.ask] : [];
	});

const backends = () => useAgentHostBuildStore.getState().backends;
const older = (agents: readonly Agent[]) =>
	olderAgents(agents, [project], backends(), { local: INSTALLED });

beforeEach(resetAgentHostBuildReadsForTest);

describe("Update agents reads its agents' Hosts from their backend", () => {
	it("finds the older agents on this computer that Hmux's census found", async () => {
		const agents = [
			agent("pane", "Builder"),
			agent("nopane", "Reviewer"),
			agent("current", "Current"),
			agent("gone", "Gone"),
			agent("chat", "Chat", {
				interactionProfile: {
					kind: "structured_protocol",
					backendProfileId: "local",
					interactionSessionId: "interaction-1",
				} as unknown as Agent["interactionProfile"],
			}),
		];
		// One agent shows in a pane and one doesn't: the backend is asked about
		// the agents it owns, not about the panes.
		const layouts = {
			desktop: {
				panels: {
					"agent:pane": {
						contentComponent: "agent",
						params: { agentRef: { agentId: "pane" } },
					},
				},
			},
		};
		useStore.setState({ agents, projects: [project], layouts });
		expect(agentPaneLocations(layouts).map((one) => one.agentId)).toEqual([
			"pane",
		]);
		// More ended sessions than a list holds come before the agents.
		const ended = Array.from({ length: 130 }, (_, index) =>
			row(`ended-${index}`, "exited", "0.2.120+old"),
		);
		const { request, bodies } = backend([
			...ended,
			row("shell", "healthy", "0.2.140+abc"),
			row("session-pane", "healthy", "0.2.142+f384a6bb3981"),
			row("session-nopane", "healthy", "0.2.136+abc"),
			row("session-current", "healthy", "0.2.153+def"),
			row("session-gone", "exited", "0.2.142+abc"),
			row("session-chat", "healthy", "0.2.142+abc"),
		]);

		await readAgentHostBuilds("local", request);

		// What Hmux's census rule found on this fixture, before the reads
		// replaced it (#2694).
		expect(older(agents)).toEqual([
			{
				agentId: "pane",
				sessionId: "session-pane",
				name: "Builder",
				profileId: "local",
				fromVersion: "0.2.142",
				toVersion: INSTALLED,
			},
			{
				agentId: "nopane",
				sessionId: "session-nopane",
				name: "Reviewer",
				profileId: "local",
				fromVersion: "0.2.136",
				toVersion: INSTALLED,
			},
		]);
		expect(bodies).toEqual([
			{
				schemaVersion: 1,
				probeBudgetMs: 5_000,
				maxItems: 128,
				prioritized: ["pane", "nopane", "current", "gone"].map((id) => ({
					sessionId: `session-${id}`,
					workspaceId: "workspace-1",
				})),
			},
		]);
		expect(backends().local?.readAgain).toBe(false);
	});

	it("asks about more agents than a list holds in batches of 128", async () => {
		const agents = Array.from({ length: 130 }, (_, index) =>
			agent(`a${index}`, `Agent ${String(index).padStart(3, "0")}`),
		);
		useStore.setState({ agents, projects: [project] });
		const { request, bodies } = backend(
			agents.map((one) => row(String(one.sessionId), "healthy", "0.2.150+abc")),
		);

		await readAgentHostBuilds("local", request);

		expect(
			bodies.map((body) => (body.prioritized as unknown[]).length),
		).toEqual([128, 2]);
		expect(older(agents)).toHaveLength(130);
	});

	it("keeps of each asked session only its Host build and liveness, and drops every other row", async () => {
		const agents = [
			agent("older", "Older"),
			agent("dev", "Dev build"),
			agent("ended", "Ended"),
			agent("unprobed", "Unprobed"),
			agent("missing", "Missing"),
		];
		const { request } = backend([
			row("session-older", "healthy", "0.2.150+abc"),
			// The same session ID in another workspace is another session.
			row("session-dev", "healthy", "0.2.140+abc", "workspace-2"),
			row("session-dev", "healthy", "dev-build"),
			row("session-ended", "stale_transport", "0.2.150+abc"),
			row("session-unprobed", "unprobed", "0.2.150+abc"),
			row("not-asked", "healthy", "0.2.100+abc"),
		]);

		const read = await readBackendHostBuilds(asks(agents), request);

		const asked = (id: string) => ({
			agentId: id,
			sessionId: `session-${id}`,
			workspaceId: "workspace-1",
		});
		expect(read).toEqual({
			older: {
				...asked("older"),
				build: { kind: "running", release: "0.2.150" },
			},
			dev: { ...asked("dev"), build: { kind: "unreleased" } },
			ended: { ...asked("ended"), build: { kind: "stopped" } },
			unprobed: { ...asked("unprobed"), build: { kind: "unprobed" } },
			missing: { ...asked("missing"), build: { kind: "unprobed" } },
		});
	});

	it("keeps the last answer through a failed read, and reads it again at the next watch pass", async () => {
		const agents = [agent("older", "Older")];
		useStore.setState({ agents, projects: [project] });
		const good = backend([row("session-older", "healthy", "0.2.150+abc")]);
		const failing: DureBackendRequester = async () => {
			throw new Error("backend_unreachable");
		};

		await readAgentHostBuilds("local", good.request);
		await readAgentHostBuilds("local", failing);
		expect(backends().local?.readAgain).toBe(true);
		expect(older(agents)).toHaveLength(1);

		readAgentHostBuildsAtPass("local", INSTALLED, good.request);
		await vi.waitFor(() => expect(good.bodies).toHaveLength(2));
		await vi.waitFor(() => expect(backends().local?.readAgain).toBe(false));
		// A pass that finds nothing to read again reads nothing.
		readAgentHostBuildsAtPass("local", INSTALLED, good.request);
		expect(good.bodies).toHaveLength(2);
	});

	it("reads a backend again at the next watch pass when an asked session came back unprobed", async () => {
		const agents = [agent("older", "Older")];
		useStore.setState({ agents, projects: [project] });
		const slow = backend([row("session-older", "unprobed", "0.2.150+abc")]);

		readAgentHostBuildsAtPass("local", INSTALLED, slow.request);
		await vi.waitFor(() => expect(backends().local?.readAgain).toBe(true));
		expect(older(agents)).toEqual([]);

		const probed = backend([row("session-older", "healthy", "0.2.150+abc")]);
		readAgentHostBuildsAtPass("local", INSTALLED, probed.request);
		await vi.waitFor(() => expect(older(agents)).toHaveLength(1));
	});

	it("reads once more after a read that was going when it was asked", async () => {
		const agents = [agent("older", "Older")];
		useStore.setState({ agents, projects: [project] });
		const { request, bodies } = backend([
			row("session-older", "healthy", "0.2.150+abc"),
		]);

		const first = readAgentHostBuilds("local", request);
		readAgentHostBuildsAtPass("local", "0.2.154", request);
		void readAgentHostBuilds("local", request);
		await first;

		await vi.waitFor(() => expect(bodies).toHaveLength(2));
	});

	it("says nothing of an agent that moved to another Host since it was asked", async () => {
		const before = agent("older", "Older", {
			runtimeBinding: managedBindingFixture({
				sessionId: "session-older",
				workspaceId: "workspace-1",
				stopFence: stopFenceFixture({ terminalEpoch: "terminal-1" }),
			}),
		});
		useStore.setState({ agents: [before], projects: [project] });
		await readAgentHostBuilds(
			"local",
			backend([row("session-older", "healthy", "0.2.150+abc")]).request,
		);
		expect(older([before])).toHaveLength(1);

		// A restart or Refresh records the new Host in its binding.
		const after = agent("older", "Older", {
			runtimeBinding: managedBindingFixture({
				sessionId: "session-older",
				workspaceId: "workspace-1",
				stopFence: stopFenceFixture({ terminalEpoch: "terminal-2" }),
			}),
		});

		expect(older([after])).toEqual([]);
	});

	it("carries hostLaunchMode launchd_starter from sessions.list onto older-agent candidates (#4060)", async () => {
		const started = agent("starter", "Starter");
		const direct = agent("direct", "Direct");
		useStore.setState({ agents: [started, direct], projects: [project] });
		await readAgentHostBuilds(
			"local",
			backend([
				{
					...row("session-starter", "healthy", "0.2.150+abc"),
					hostLaunchMode: "launchd_starter",
				},
				{
					...row("session-direct", "healthy", "0.2.150+abc"),
					hostLaunchMode: "direct",
				},
			]).request,
		);

		const candidates = older([started, direct]);
		expect(candidates.find((c) => c.agentId === "starter")?.hostLaunchMode).toBe(
			"launchd_starter",
		);
		expect(
			candidates.find((c) => c.agentId === "direct")?.hostLaunchMode,
		).toBeUndefined();
	});
});
