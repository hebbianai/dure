import { describe, expect, it, vi } from "vitest";
import type { AgentManagerChoiceV1 } from "@/lib/agents/relations/agentManagerChoice";
import {
	agentManagerSourceHere,
	agentManagerUnsupported,
	chooseAgentManager,
	readAgentManagerLinks,
	setAgentName,
} from "@/lib/ipc/dureAgentManager";
import { agentRuntimeBackendEnvelope } from "@/test/dureAgentRuntimeFixtures";

const envelope = agentRuntimeBackendEnvelope();
const profileId = envelope.routeAuthority.profileId;
const answer = (result: unknown) => ({ ...envelope, result });
const missing = (capability: string) => ({
	code: "backend_transport_capability_missing",
	message: "missing",
	details: { capability },
});
const lead = { sessionId: "s-lead", workspaceId: "ws", leadAgentId: "lead" };

describe("readAgentManagerLinks", () => {
	it("reads an override separately from the starting parent and listing", async () => {
		const invoke = vi.fn().mockResolvedValue(answer({
			schemaVersion: 1,
			links: [{agentId: "worker", runParent: lead, managerChoice: {topLevel: true}}],
			noticeParents: {worker: "new-lead"},
			unread: [],
		}));
		const {links} = await readAgentManagerLinks({profileId}, ["worker"], invoke);
		expect(links.get("worker")).toMatchObject({runParent: lead, noticeParentId:"new-lead"});
	});

	it("reads each Agent's Run parent and recorded choice", async () => {
		const invokeCommand = vi.fn().mockResolvedValue(
			answer({
				schemaVersion: 1,
				links: [
					{ agentId: "worker-1", runParent: lead },
					{ agentId: "worker-2", managerChoice: { topLevel: true } },
					{
						agentId: "worker-3",
						runParent: { agentId: "lead" },
						managerChoice: { agentId: "other" },
					},
				],
				unread: ["worker-4"],
				leadsNotTold: ["worker-1"],
			}),
		);
		const read = await readAgentManagerLinks(
			{ profileId },
			["worker-1", "worker-2", "worker-3", "worker-4", "worker-5"],
			invokeCommand,
		);
		expect(invokeCommand.mock.calls[0][1]).toMatchObject({
			operation: "agent_manager.links",
			body: {
				schemaVersion: 1,
				agentIds: ["worker-1", "worker-2", "worker-3", "worker-4", "worker-5"],
			},
		});
		expect(read).toEqual({
			links: new Map([
				["worker-1", { runParent: lead, managerChoice: null, leadNotTold: true }],
				["worker-2", { managerChoice: { topLevel: true }, leadNotTold: false }],
				[
					"worker-3",
					{
						runParent: { agentId: "lead" },
						managerChoice: { agentId: "other" },
						leadNotTold: false,
					},
				],
				// None is an answer too, and no answer is none.
				["worker-5", { managerChoice: null, leadNotTold: false }],
			]),
			unread: new Set(["worker-4"]),
		});
	});

	it("reads what each Agent is called, and refuses a malformed name", async () => {
		const read = (names: unknown) =>
			readAgentManagerLinks(
				{ profileId },
				["worker-1", "worker-2", "worker-3"],
				vi.fn().mockResolvedValue(
					answer({ schemaVersion: 1, links: [], unread: [], names }),
				),
			);
		expect(
			(await read({ "worker-1": "서버 메시지", "worker-2": null })).names,
		).toEqual(
			new Map([
				["worker-1", "서버 메시지"],
				["worker-2", null],
			]),
		);
		expect((await read(undefined)).names).toBeUndefined();
		for (const names of [[], null, "names", { "worker-1": 1 }, { stranger: "x" }]) {
			await expect(read(names)).rejects.toMatchObject({
				code: "agent_manager_response_invalid",
			});
		}
	});

	it("refuses a malformed list of leads that are told nothing (#4149)", async () => {
		for (const leadsNotTold of [{}, null, [1], ["stranger"]]) {
			const invokeCommand = vi
				.fn()
				.mockResolvedValue(answer({ schemaVersion: 1, links: [], unread: [], leadsNotTold }));
			await expect(
				readAgentManagerLinks({ profileId }, ["worker-1"], invokeCommand),
			).rejects.toMatchObject({ code: "agent_manager_response_invalid" });
		}
	});

	it("reads the schedule that began an Agent's Run beside the names", async () => {
		const read = (scheduleNames: unknown) =>
			readAgentManagerLinks(
				{ profileId },
				["worker-1"],
				vi.fn().mockResolvedValue(
					answer({ schemaVersion: 1, links: [], unread: [], names: { "worker-1": null }, scheduleNames }),
				),
			);
		expect((await read({ "worker-1": "Morning triage" })).scheduleNames).toEqual(
			new Map([["worker-1", "Morning triage"]]),
		);
		expect((await read(undefined)).scheduleNames).toEqual(new Map());
		await expect(read({ "worker-1": null })).rejects.toMatchObject({
			code: "agent_manager_response_invalid",
		});
	});

	it("answers with Run parents only from a backend that predates manager links", async () => {
		const invokeCommand = vi
			.fn()
			.mockRejectedValueOnce(missing("agent_manager.v1"))
			.mockResolvedValueOnce(
				answer({
					schemaVersion: 1,
					runParents: [{ agentId: "worker-1", runParent: lead }],
					unread: [],
				}),
			);
		const read = await readAgentManagerLinks(
			{ profileId },
			["worker-1"],
			invokeCommand,
		);
		expect(invokeCommand.mock.calls[1][1]).toMatchObject({
			operation: "agent_spawn.parents",
		});
		expect(read).toEqual({
			links: new Map([["worker-1", { runParent: lead }]]),
			unread: new Set(),
		});
	});

	it.each([
		["an Agent not asked about", { agentId: "stranger", runParent: lead }],
		["an Agent with no fact", { agentId: "worker-1" }],
		["an unknown field", { agentId: "worker-1", runParent: lead, extra: 1 }],
		[
			"a malformed choice",
			{ agentId: "worker-1", managerChoice: { topLevel: false } },
		],
	])("refuses an answer with %s", async (_label, entry) => {
		const invokeCommand = vi
			.fn()
			.mockResolvedValue(
				answer({ schemaVersion: 1, links: [entry], unread: [] }),
			);
		await expect(
			readAgentManagerLinks({ profileId }, ["worker-1"], invokeCommand),
		).rejects.toMatchObject({ code: "agent_manager_response_invalid" });
	});
});

describe("chooseAgentManager", () => {
	it("distinguishes a client parent from a worker without a Run parent", async () => {
		for (const managerChoice of [
			{ agentId: "lead" },
			{ topLevel: true },
			{ runParent: true },
		] as const) {
			const invoke = vi.fn().mockResolvedValue(
				answer({
					schemaVersion: 1,
					managerChoice,
					agents: [{ agentId: "worker", changed: true }],
					unchangedResults: ["worker"],
				}),
			);
			const result = await chooseAgentManager(
				"local",
				["worker"],
				managerChoice,
				false,
				invoke,
			);
			expect(result?.get("worker")).toBe("unchanged");
		}
	});

	it("keeps the recipient for each list-only move and quiet return", async () => {
		const managerChoice = { runParent: true } as const;
		const invoke = vi.fn().mockResolvedValue(answer({
			schemaVersion: 1, managerChoice,
			agents: ["linked", "quiet"].map((agentId) => ({ agentId, changed: true })),
			unchangedResults: ["linked"], leadsNotTold: ["quiet"],
			noticeParents: { linked: "remote", quiet: "lead" }, names: { lead: "Sam" },
		}));
		const result = await chooseAgentManager("local", ["linked", "quiet"], managerChoice, false, invoke);
		expect(result?.get("linked")).toEqual({ reason: "unchanged", agentId: "remote" });
		expect(result?.get("quiet")).toEqual({ reason: "quiet", agentId: "lead", name: "Sam" });
	});

	it("reports disabled notices separately from listing-only moves", async () => {
		const managerChoice = { agentId: "lead" };
		const invoke = vi
			.fn()
			.mockResolvedValue(
				answer({
					schemaVersion: 1,
					managerChoice,
					agents: [{ agentId: "worker", changed: true }],
					leadsNotTold: ["worker"],
				}),
			);
		expect(
			(
				await chooseAgentManager(
					profileId,
					["worker"],
					managerChoice,
					false,
					invoke,
				)
			)?.get("worker"),
		).toBe("quiet");
	});
	it("reads the retained notice recipient from a confirmed top-level move", async () => {
		const invoke = vi.fn().mockResolvedValue(answer({
			schemaVersion: 1,
			managerChoice: { topLevel: true },
			agents: [{ agentId: "worker", changed: true }, { agentId: "quiet", changed: true }],
			noticeParents: { worker: "new-lead" },
			names: { "new-lead": "Sam" },
			leadsNotTold: ["quiet"],
		}));
		const heardBy = await chooseAgentManager(profileId, ["worker", "quiet"], { topLevel: true }, false, invoke);
		expect(heardBy).toEqual(new Map([["worker", { agentId: "new-lead", name: "Sam" }]]));
	});

	it("records a choice and checks the receipt names every Agent in order", async () => {
		const invokeCommand = vi.fn().mockResolvedValue(
			answer({
				schemaVersion: 1,
				managerChoice: { agentId: "lead" },
				agents: [
					{ agentId: "worker-1", changed: true },
					{ agentId: "worker-2", changed: false },
				],
			}),
		);
		await chooseAgentManager(
			profileId,
			["worker-1", "worker-2"],
			{ agentId: "lead" },
			false,
			invokeCommand,
		);
		expect(invokeCommand.mock.calls[0][1]).toMatchObject({
			operation: "agent_manager.choose",
			body: {
				caller: null,
				schemaVersion: 1,
				agentIds: ["worker-1", "worker-2"],
				managerChoice: { agentId: "lead" },
			},
		});
		invokeCommand.mockResolvedValue(
			answer({
				schemaVersion: 1,
				managerChoice: { agentId: "lead" },
				agents: [{ agentId: "worker-2", changed: true }],
			}),
		);
		await expect(
			chooseAgentManager(
				profileId,
				["worker-1", "worker-2"],
				{ agentId: "lead" },
				false,
				invokeCommand,
			),
		).rejects.toMatchObject({ code: "agent_manager_response_invalid" });
	});

	it("passes on the backend's refusal and names an older backend", async () => {
		const refusing = vi.fn().mockRejectedValue({
			code: "agent_manager_manager_below",
			message: "loop",
			details: { disposition: "terminal" },
		});
		await expect(
			chooseAgentManager(
				profileId,
				["worker-1"],
				{ topLevel: true },
				false,
				refusing,
			),
		).rejects.toMatchObject({
			code: "agent_manager_manager_below",
			failure: { kind: "operation", disposition: "terminal" },
		});
		const older = vi.fn().mockRejectedValue(missing("agent_manager.v1"));
		const error = await chooseAgentManager(
			profileId,
			["worker-1"],
			{ topLevel: true },
			false,
			older,
		).catch((reason: unknown) => reason);
		expect(agentManagerUnsupported(error)).toBe(true);
	});

	/** Every backend asked, what it was asked to record, and its receipt. */
	function backends(fails: (body: Record<string, unknown>) => unknown) {
		const asked: unknown[] = [];
		const invokeCommand = vi.fn(async (_command: string, args: unknown) => {
			const { route, body } = args as {
				route: { profileId: string };
				body: { agentIds: string[]; managerChoice: unknown };
			};
			asked.push([route.profileId, body]);
			const failure = fails(body);
			if (failure) throw failure;
			return {
				...envelope,
				routeAuthority: {
					...envelope.routeAuthority,
					profileId: route.profileId,
				},
				result: {
					schemaVersion: 1,
					managerChoice: body.managerChoice,
					agents: body.agentIds.map((agentId) => ({ agentId, changed: true })),
				},
			};
		});
		return { asked, invokeCommand };
	}
	const under = { agentId: "lead-here" };
	const letGo = {
		schemaVersion: 1,
		profileId: "build-box",
		agentIds: ["worker"],
		managerChoice: { runParent: true },
	};

	it("tells only this computer's backend that a server's Agent goes under one here", async () => {
		const f = backends(() => undefined);
		const answer = await chooseAgentManager(
			"build-box",
			["worker"],
			under,
			true,
			f.invokeCommand,
		);
		expect(f.asked).toEqual([["local", { ...letGo, managerChoice: under }]]);
		expect(answer?.get("worker")).toBe("unchanged");
	});

	it("retries only missing notice support as a listing move", async () => {
		const f = backends(
			(body) => "caller" in body && missing("agent_manager.notices.v1"),
		);
		const result = await chooseAgentManager(
			"local",
			["worker"],
			under,
			false,
			f.invokeCommand,
		);
		expect(result?.get("worker")).toBe("update");
		expect(f.asked).toHaveLength(2);
		expect(f.asked[1]).toEqual([
			"local",
			{ schemaVersion: 1, agentIds: ["worker"], managerChoice: under },
		]);
	});

	it("reports a listing without a Run parent", async () => {
		const invoke = vi
			.fn()
			.mockResolvedValue(
				answer({
					schemaVersion: 1,
					managerChoice: under,
					agents: [{ agentId: "worker", changed: true }],
					listingOnly: ["worker"],
				}),
			);
		expect(
			(
				await chooseAgentManager(profileId, ["worker"], under, false, invoke)
			)?.get("worker"),
		).toBe("unsent");
	});

	it("has this computer let go of a server's Agent that goes anywhere else", async () => {
		const move = async (
			managerChoice: AgentManagerChoiceV1,
			fails: Parameters<typeof backends>[0] = () => undefined,
		) => {
			const f = backends(fails);
			const error = await chooseAgentManager(
				"build-box",
				["worker"],
				managerChoice,
				false,
				f.invokeCommand,
			).catch((reason: unknown) => reason);
			return { asked: f.asked, failed: error !== undefined };
		};
		const onServer = (managerChoice: AgentManagerChoiceV1) => [
			"build-box",
			{ schemaVersion: 1, agentIds: ["worker"], managerChoice, caller: null },
		];
		const here = ["local", letGo];
		const top = { topLevel: true } as const;
		const there = { agentId: "lead-there" };
		const back = { runParent: true } as const;
		// Top level and back must release the local listing first.
		const away = (body: Record<string, unknown>) =>
			!body.profileId && missing("x");
		for (const choice of [top, back]) {
			const asked = [here, onServer(choice)];
			expect(await move(choice)).toEqual({ asked, failed: false });
			expect(await move(choice, away)).toEqual({ asked, failed: true });
		}
		// Under another there, what the server refuses changes nothing here.
		const asked = [onServer(there), here];
		expect(await move(there)).toEqual({ asked, failed: false });
		expect(await move(there, away)).toEqual({
			asked: [onServer(there)],
			failed: true,
		});
		// An older backend has no record to let go of; a failing one may.
		const older = (body: Record<string, unknown>) =>
			missing(body.profileId ? "agent_manager.servers.v1" : "agent_manager.v1");
		expect((await move(back, older)).failed).toBe(false);
		expect((await move(top, older)).failed).toBe(true);
		expect(await move(top, (body) => body.profileId && missing("x"))).toEqual({
			asked: [here],
			failed: true,
		});
	});
});

it("asks this computer's backend about a server's Agents by that server's profile", async () => {
	const invokeCommand = vi
		.fn()
		.mockRejectedValue(missing("agent_manager.servers.v1"));
	const error = await readAgentManagerLinks(
		agentManagerSourceHere("build-box"),
		["worker"],
		invokeCommand,
	).catch((reason: unknown) => reason);
	// It isn't asked for Run parents instead: it has none of a server's.
	expect(agentManagerUnsupported(error)).toBe(true);
	expect(invokeCommand).toHaveBeenCalledExactlyOnceWith(
		"dure_backend_request",
		expect.objectContaining({
			route: expect.objectContaining({ profileId: "local" }),
			body: { schemaVersion: 1, profileId: "build-box", agentIds: ["worker"] },
		}),
	);
});

describe("setAgentName", () => {
	const answering = (result: unknown) => vi.fn().mockResolvedValue(answer(result));

	it("gives an Agent a name and resolves to the one that stands", async () => {
		const invokeCommand = answering({ schemaVersion: 1, name: "Release", changed: false });
		const change = { agentId: "agent-1", name: "Login", initial: true } as const;
		expect(await setAgentName(profileId, change, invokeCommand)).toBe("Release");
		expect(invokeCommand.mock.calls[0][1]).toMatchObject({
			operation: "agent_name.set",
			body: { schemaVersion: 1, ...change },
		});
	});

	it("resolves to null once nobody names the Agent, and refuses a malformed answer", async () => {
		const change = { agentId: "agent-1", name: null };
		expect(
			await setAgentName(profileId, change, answering({ schemaVersion: 1, name: null })),
		).toBeNull();
		await expect(
			setAgentName(profileId, change, answering({ schemaVersion: 1 })),
		).rejects.toMatchObject({ code: "agent_manager_response_invalid" });
	});
});
