import { beforeEach, describe, expect, it } from "vitest";
import {
	type AgentHostAsk,
	noteAgentRestarted,
	readAgentHostBuilds,
	readBackendHostBuilds,
	useAgentHostBuildStore,
} from "@/lib/agents/agentHostBuildRead";
import { agentHostAsk, olderAgents } from "@/lib/agents/agentUpdate";
import type {
	DureBackendRequester,
	DureBackendResponse,
} from "@/lib/ipc/dureBackend";
import {
	managedAgentFixture,
	managedBindingFixture,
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
		const asked = body.prioritized as { sessionId: string; workspaceId: string }[];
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

beforeEach(() => {
	useAgentHostBuildStore.setState({ backends: {} });
});

describe("Update agents reads its agents' Hosts from their backend", () => {
	it("finds the older agents on this computer that Hmux's census found", async () => {
		const agents = [
			// One shows in a pane and one doesn't: the backend is asked about
			// the agents it owns, not about the panes.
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
				runtimeBinding: undefined,
			}),
		];
		// More ended sessions than a list holds come before the agents.
		const ended = Array.from({ length: 130 }, (_, index) =>
			row(`ended-${index}`, "exited", "0.2.120+old"),
		);
		const catalog = [
			...ended,
			row("shell", "healthy", "0.2.140+abc"),
			row("session-pane", "healthy", "0.2.142+f384a6bb3981"),
			row("session-nopane", "healthy", "0.2.136+abc"),
			row("session-current", "healthy", "0.2.153+def"),
			row("session-gone", "exited", "0.2.142+abc"),
			row("session-chat", "healthy", "0.2.142+abc"),
		];
		const { request, bodies } = backend(catalog);

		const read = await readBackendHostBuilds(asks(agents), request);
		const fromBackend = olderAgents(
			agents,
			[project],
			{ local: { agents: read, failed: false } },
			{ local: INSTALLED },
		);

		// What Hmux's census rule found on this fixture, before the reads
		// replaced it (#2694).
		expect(fromBackend).toEqual([
			{
				agentId: "pane",
				sessionId: "session-pane",
				name: "Builder",
				fromVersion: "0.2.142",
				toVersion: INSTALLED,
			},
			{
				agentId: "nopane",
				sessionId: "session-nopane",
				name: "Reviewer",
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
	});

	it("asks about more agents than a list holds in batches of 128", async () => {
		const agents = Array.from({ length: 130 }, (_, index) =>
			agent(`a${index}`, `Agent ${String(index).padStart(3, "0")}`),
		);
		const { request, bodies } = backend(
			agents.map((one) =>
				row(String(one.sessionId), "healthy", "0.2.150+abc"),
			),
		);

		const read = await readBackendHostBuilds(asks(agents), request);

		expect(
			bodies.map((body) => (body.prioritized as unknown[]).length),
		).toEqual([128, 2]);
		expect(
			olderAgents(
				agents,
				[project],
				{ local: { agents: read, failed: false } },
				{ local: INSTALLED },
			),
		).toHaveLength(130);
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

		const session = (id: string) => ({
			sessionId: `session-${id}`,
			workspaceId: "workspace-1",
		});
		expect(read).toEqual({
			older: {
				...session("older"),
				build: { kind: "running", release: "0.2.150" },
			},
			dev: { ...session("dev"), build: { kind: "unchecked" } },
			ended: { ...session("ended"), build: { kind: "stopped" } },
			unprobed: { ...session("unprobed"), build: { kind: "unchecked" } },
			missing: { ...session("missing"), build: { kind: "unchecked" } },
		});
	});

	it("keeps the last answer through a failed read, and says that it failed", async () => {
		useStore.setState({ agents: [agent("older", "Older")], projects: [project] });
		const good = backend([row("session-older", "healthy", "0.2.150+abc")]);
		const answered = {
			older: {
				sessionId: "session-older",
				workspaceId: "workspace-1",
				build: { kind: "running", release: "0.2.150" },
			},
		};

		await readAgentHostBuilds("local", good.request);
		expect(useAgentHostBuildStore.getState().backends).toEqual({
			local: { agents: answered, failed: false },
		});

		await readAgentHostBuilds("local", async () => {
			throw new Error("backend_unreachable");
		});
		expect(useAgentHostBuildStore.getState().backends).toEqual({
			local: { agents: answered, failed: true },
		});

		await readAgentHostBuilds("local", good.request);
		expect(useAgentHostBuildStore.getState().backends.local?.failed).toBe(false);
	});

	it("doesn't count an agent by a read about another session than its own", () => {
		const older = agent("older", "Older");
		const reads = {
			local: {
				agents: {
					older: {
						sessionId: "session-before",
						workspaceId: "workspace-1",
						build: { kind: "running", release: "0.2.150" } as const,
					},
				},
				failed: false,
			},
		};

		expect(olderAgents([older], [project], reads, { local: INSTALLED })).toEqual([]);
	});

	it("counts an agent its restart answered for as on the new release until the next read", () => {
		const older = agent("older", "Older");
		useStore.setState({ agents: [older], projects: [project] });
		useAgentHostBuildStore.setState({
			backends: {
				local: {
					agents: {
						older: {
							sessionId: "session-older",
							workspaceId: "workspace-1",
							build: { kind: "running", release: "0.2.150" },
						},
					},
					failed: false,
				},
			},
		});
		const count = () =>
			olderAgents(
				[older],
				[project],
				useAgentHostBuildStore.getState().backends,
				{ local: INSTALLED },
			).length;
		expect(count()).toBe(1);

		noteAgentRestarted("older", INSTALLED);

		expect(count()).toBe(0);
	});
});
