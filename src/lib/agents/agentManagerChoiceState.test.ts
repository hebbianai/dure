import { afterEach, describe, expect, it, vi } from "vitest";
import { chooseAgentManagers } from "@/lib/agents/agentManagerChoiceState";
import {
	type AgentManagerLinkSyncDependencies,
	installAgentManagerLinkSync,
} from "@/lib/agents/agentManagerLinkSync";
import { reportAgentManagerMoveFailures } from "@/lib/agents/agentManagerMoveReport";
import { withReportedAgentManagerLinks } from "@/lib/agents/relations/agentManagerLink";
import { currentLang, setLang } from "@/lib/i18n";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import * as toast from "@/lib/toast";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";

function chatAgent(id: string, backendProfileId: string): Agent {
	return {
		...managedAgentFixture({ id }),
		runtimeBinding: undefined,
		interactionProfile: {
			schemaVersion: 1,
			kind: "structured_protocol",
			backendProfileId,
		},
	} as Agent;
}

const before = useStore.getState().agents;
afterEach(() => useStore.setState({ agents: before }));

const choiceOf = (id: string) =>
	useStore.getState().agents.find((agent) => agent.id === id)?.managerChoice;

describe("chooseAgentManagers", () => {
	it.each([
		["unchanged", "Scout moved in the list only. Its results don't follow the move."],
		[{ reason: "unchanged", agentId: "unknown" }, "Scout moved in the list only. Its results still go to the agent that started it."],
		[{ reason: "unchanged", agentId: "lead" }, "Scout moved in the list only. Its results still go to Sam."],
		[{ reason: "unchanged", agentId: "unknown", name: "Lee" }, "Scout moved in the list only. Its results still go to Lee."],
		[{ reason: "quiet", agentId: "unknown", name: "Lee" }, "Scout moved. Its notices are off, so Lee won't hear from it."],
		["unsent", "Scout moved in the list only. It tells nobody of its results."],
		["update", "Scout moved in the list only. Update Dure on this computer so its results follow the move."],
		[
			"quiet",
			"Scout moved. Its notices are off, so Sam won't hear from it.",
		],
	] as const)("explains a move with results %s", async (notice, reason) => {
		const lang = currentLang();
		setLang("en");
		const show = vi.spyOn(toast, "showToast").mockReturnValue(1);
		try {
			const worker = managedAgentFixture({ id: "worker", name: "Scout", nameSupplied: true });
			const lead = managedAgentFixture({ id: "lead", name: "Sam", nameSupplied: true });
			useStore.setState({ agents: [worker, lead] });
			await chooseAgentManagers(
				["worker"],
				{ agentId: "lead" },
				async () => new Map([["worker", notice]]),
			);
			expect(show.mock.calls.map(([text]) => text)).toEqual([
				reason,
			]);
		} finally {
			show.mockRestore();
			setLang(lang);
		}
	});

	it.each(["chat", "ssh"])("names the saved server for an older %s backend", async (kind) => {
		const lang = currentLang();
		setLang("en");
		const show = vi.spyOn(toast, "showToast").mockReturnValue(1);
		const { sshHosts } = useStore.getState();
		try {
			const worker = kind === "chat" ? chatAgent("worker", "build-box") : managedAgentFixture({
				id: "worker",
				runtimeBinding: {
					schemaVersion: 1, runtime: "hmux_managed_v1", source: "ssh", hostId: "build-box",
					backendProfileId: "other-profile", sessionId: "s", workspaceId: "ws",
					createIdempotencyKey: "create", commandBridgeNonce: "nonce",
				},
			});
			useStore.setState({
				agents: [{ ...worker, name: "Scout", nameSupplied: true }],
				sshHosts: [{ id: "build-box", name: "Studio", host: "example.org", port: 22, user: "me", auth: "auto" }],
			});
			await chooseAgentManagers(["worker"], { runParent: true }, async () => new Map([["worker", "update" as const]]));
			expect(show.mock.calls.map(([text]) => text)).toEqual([
				"Scout moved in the list only. Update Dure on Studio so its results follow the move.",
			]);
		} finally {
			useStore.setState({ sshHosts });
			show.mockRestore();
			setLang(lang);
		}
	});

	it("reports a silent server worker without naming its linked parent", async () => {
		const lang = currentLang();
		setLang("en");
		const show = vi.spyOn(toast, "showToast").mockReturnValue(1);
		try {
			useStore.setState({ agents: [
				{ ...chatAgent("worker", "server"), name: "Scout", nameSupplied: true, leadNotTold: true },
				managedAgentFixture({ id: "lead" }),
			] });
			await chooseAgentManagers(["worker"], { agentId: "lead" }, async () =>
				new Map([["worker", { reason: "unchanged" as const, agentId: "lead", name: "Sam" }]]),
			);
			expect(show.mock.calls.map(([text]) => text)).toEqual([
				"Scout moved in the list only. It tells nobody of its results.",
			]);
		} finally {
			show.mockRestore();
			setLang(lang);
		}
	});

	const names = { workerName: "Scout", parentName: "Sam", workerId: "worker", parentId: "lead" };
	it.each([
		["agent_manager_start_gone", { workerId: "worker", workerName: "Scout" }, ["worker"], "The agent that started Scout has ended, so Scout can't go back to it. It tells nobody of its results."],
		["agent_manager_start_gone", names, ["worker"], "The agent that started Scout has ended, so Scout can't go back to it. Its results still go to Sam."],
		["agent_manager_steer_pending", names, ["worker"], "Couldn't move Scout while Sam was receiving a message. Try again."],
		["agent_manager_steer_pending", names, ["other", "worker"], "Couldn't move 2 agents. Couldn't move Scout while Sam was receiving a message. Try again."],
		["agent_manager_start_gone", {}, ["worker"], "The backend didn't record the move. Try again."],
	] as const)("reports %s for %j and %j", async (code, details, ids, expected) => {
		const lang = currentLang();
		setLang("en");
		const show = vi.spyOn(toast, "showErrorToast").mockReturnValue(1);
		try {
			useStore.setState({ agents: ids.map((id) => managedAgentFixture({ id })) });
			const failures = await chooseAgentManagers(ids, { runParent: true }, async () => {
				throw new DureBackendRequestError(code, "refused", { kind: "operation", disposition: "retry_same" }, details);
			});
			reportAgentManagerMoveFailures(failures);
			expect(show.mock.calls.map(([text]) => text)).toEqual([expected]);
		} finally {
			show.mockRestore();
			setLang(lang);
		}
	});

	it.each([
		["an older backend", undefined, false, ""],
		["a transferred parent", "new-lead", false, " Its results still go to Sam."],
		["no parent", undefined, false, ""],
		["notices disabled", "new-lead", true, ""],
	] as const)("reports a confirmed top-level move with %s", async (scenario, recipient, quiet, suffix) => {
		const lang = currentLang();
		setLang("en");
		const show = vi.spyOn(toast, "showToast").mockReturnValue(1);
		try {
			useStore.setState({
				agents: [
					managedAgentFixture({
						id: "worker",
						name: "Scout",
						nameSupplied: true,
						runParent: recipient ? { agentId: "original" } : undefined,
						leadNotTold: quiet || undefined,
					}),
				],
			});
			await chooseAgentManagers(["worker"], { topLevel: true }, async () =>
				scenario === "an older backend" ? new Map([["worker", "update" as const]]) :
				recipient && !quiet ? new Map([["worker", { agentId: recipient, name: "Sam" }]]) : undefined,
			);
			expect(show.mock.calls.map(([text]) => text)).toEqual([`Scout is at the top level now.${suffix}`]);
		} finally {
			show.mockRestore();
			setLang(lang);
		}
	});

	it("asks each backend that runs some of the agents once, and records what it confirmed", async () => {
		useStore.setState({
			agents: [
				managedAgentFixture({ id: "lead" }),
				managedAgentFixture({ id: "worker-1" }),
				managedAgentFixture({ id: "worker-2" }),
				chatAgent("remote-worker", "remote-a"),
			],
		});
		const choose = vi.fn(async () => undefined);
		const failures = await chooseAgentManagers(
			["worker-1", "lead", "remote-worker", "worker-2"],
			{ agentId: "lead" },
			choose,
		);
		expect(failures).toEqual([]);
		// The manager itself is never put under itself.
		expect(choose.mock.calls).toEqual([
			["local", ["worker-1", "worker-2"], { agentId: "lead" }, false],
			// The lead is this computer's, which a server knows nothing of.
			["remote-a", ["remote-worker"], { agentId: "lead" }, true],
		]);
		for (const id of ["worker-1", "worker-2", "remote-worker"]) {
			expect(choiceOf(id)).toEqual({ agentId: "lead" });
		}
		expect(choiceOf("lead")).toBeUndefined();
	});

	it("keeps a later move when an earlier one is refused", async () => {
		useStore.setState({
			agents: [
				managedAgentFixture({ id: "lead" }),
				managedAgentFixture({ id: "worker-1" }),
			],
		});
		let refuse: (error: Error) => void = () => undefined;
		const first = chooseAgentManagers(
			["worker-1"],
			{ agentId: "lead" },
			() =>
				new Promise((_, reject) => {
					refuse = reject;
				}),
		);
		await chooseAgentManagers(
			["worker-1"],
			{ topLevel: true },
			async () => undefined,
		);
		refuse(new Error("refused"));
		expect(await first).toEqual([
			{
				reason: "refused",
				agentIds: ["worker-1"],
				code: "agent_manager_choice_failed",
			},
		]);
		expect(choiceOf("worker-1")).toEqual({ topLevel: true });
	});

	it("shows the move at once, before any backend answers", () => {
		useStore.setState({
			agents: [
				managedAgentFixture({ id: "lead" }),
				managedAgentFixture({ id: "worker-1" }),
			],
		});
		void chooseAgentManagers(
			["worker-1"],
			{ agentId: "lead" },
			() => new Promise(() => undefined),
		);
		expect(choiceOf("worker-1")).toEqual({ agentId: "lead" });
	});

	it("puts an agent back where it was when its backend is older or refuses, naming the refusal", async () => {
		useStore.setState({
			agents: [
				{
					...managedAgentFixture({ id: "unbacked" }),
					runtimeBinding: undefined,
				},
				managedAgentFixture({ id: "worker-1" }),
				{
					...chatAgent("old-worker", "old-remote"),
					managerChoice: { agentId: "lead" },
				},
				chatAgent("busy-worker", "busy-remote"),
			],
		});
		const choose = vi.fn(async (profileId: string) => {
			if (profileId === "old-remote") {
				throw new DureBackendRequestError(
					"backend_transport_capability_missing",
					"missing",
					{ kind: "transport" },
					{ capability: "agent_manager.v1" },
				);
			}
			if (profileId === "busy-remote") {
				throw new DureBackendRequestError(
					"backend_busy",
					"The backend is busy.",
					{ kind: "operation", disposition: "retry_same" },
				);
			}
			return undefined;
		});
		const failures = await chooseAgentManagers(
			["unbacked", "worker-1", "old-worker", "busy-worker"],
			{ topLevel: true },
			choose,
		);
		expect(failures).toEqual(
			expect.arrayContaining([
				{ reason: "backend_outdated", agentIds: ["old-worker"] },
				{ reason: "refused", agentIds: ["busy-worker"], code: "backend_busy" },
			]),
		);
		expect(failures).toHaveLength(2);
		expect(choiceOf("worker-1")).toEqual({ topLevel: true });
		expect(choiceOf("unbacked")).toEqual({ topLevel: true });
		expect(choiceOf("old-worker")).toEqual({ agentId: "lead" });
		expect(choiceOf("busy-worker")).toBeUndefined();
	});

	it("keeps a move of an agent whose backend recorded another choice, while the backend decides and after", async () => {
		useStore.setState({
			agents: [
				managedAgentFixture({ id: "lead" }),
				managedAgentFixture({ id: "other" }),
				managedAgentFixture({ id: "worker-1" }),
			],
		});
		// The backend holds worker-1 under the lead, and answers so on every
		// read until it records the move.
		let recorded: { agentId: string } | { topLevel: true } = {
			agentId: "lead",
		};
		const deps: AgentManagerLinkSyncDependencies = {
			readAgents: () => useStore.getState().agents,
			subscribe: (listener) =>
				useStore.subscribe((state, previous) => {
					if (state.agents !== previous.agents) listener();
				}),
			read: async (_profile, agentIds) => ({
				links: new Map(
					agentIds
						.filter((agentId) => agentId === "worker-1")
						.map((agentId) => [agentId, { managerChoice: recorded }]),
				),
				unread: new Set(),
			}),
			record: (reported) =>
				useStore.setState((state) => {
					const agents = withReportedAgentManagerLinks(state.agents, reported);
					return agents === state.agents ? state : { agents: [...agents] };
				}),
			names: { ask: () => () => undefined },
			watch: () => () => undefined,
			now: () => 0,
			setInterval: () => 0 as unknown as ReturnType<typeof setInterval>,
			clearInterval: () => undefined,
		};
		const stop = installAgentManagerLinkSync(deps);
		await vi.waitFor(() =>
			expect(choiceOf("worker-1")).toEqual({ agentId: "lead" }),
		);

		let confirm: () => void = () => undefined;
		const moving = chooseAgentManagers(
			["worker-1"],
			{ topLevel: true },
			() =>
				new Promise<undefined>((resolve) => {
					confirm = () => {
						recorded = { topLevel: true };
						resolve(undefined);
					};
				}),
		);
		// Every write of the Agent list makes the sync record what it holds;
		// a later, unrelated write must not put the agent back either.
		await new Promise((resolve) => setTimeout(resolve, 0));
		expect(choiceOf("worker-1")).toEqual({ topLevel: true });
		useStore.setState((state) => ({ agents: [...state.agents] }));
		await new Promise((resolve) => setTimeout(resolve, 0));
		expect(choiceOf("worker-1")).toEqual({ topLevel: true });

		confirm();
		expect(await moving).toEqual([]);
		useStore.setState((state) => ({ agents: [...state.agents] }));
		await new Promise((resolve) => setTimeout(resolve, 0));
		expect(choiceOf("worker-1")).toEqual({ topLevel: true });

		// A refused move goes back to the backend's choice and stays there.
		const refused = await chooseAgentManagers(
			["worker-1"],
			{ agentId: "other" },
			async () => {
				throw new Error("refused");
			},
		);
		expect(refused).toHaveLength(1);
		useStore.setState((state) => ({ agents: [...state.agents] }));
		await new Promise((resolve) => setTimeout(resolve, 0));
		expect(choiceOf("worker-1")).toEqual({ topLevel: true });

		// So does one of an agent nobody had moved, which no answer undoes.
		await chooseAgentManagers(["other"], { agentId: "lead" }, async () => {
			throw new Error("refused");
		});
		await new Promise((resolve) => setTimeout(resolve, 0));
		expect(choiceOf("other")).toBeUndefined();
		stop();
	});

	it("keeps the choice of an agent no backend runs on its Agent record", async () => {
		useStore.setState({
			agents: [
				{ ...managedAgentFixture({ id: "lead" }), runtimeBinding: undefined },
				{ ...managedAgentFixture({ id: "solo" }), runtimeBinding: undefined },
			],
		});
		const choose = vi.fn(async () => undefined);
		expect(
			await chooseAgentManagers(["solo"], { agentId: "lead" }, choose),
		).toEqual([]);
		expect(choose).not.toHaveBeenCalled();
		expect(choiceOf("solo")).toEqual({ agentId: "lead" });
	});
});
