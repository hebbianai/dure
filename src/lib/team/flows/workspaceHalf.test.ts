import { describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import {
	emptyWorkspace,
	type WorkspaceState,
} from "@/lib/team/client/workspaceState";
import {
	createWorkspaceHalf,
	flowsWorkspaces,
	readHosted,
	readPhones,
	type TeamWorkspaceCalls,
} from "@/lib/team/flows/workspaceHalf";
import type { TeamPrincipal } from "@/lib/team/teamModel";

function calls(
	overrides: Partial<TeamWorkspaceCalls> = {},
): TeamWorkspaceCalls {
	return {
		create: vi.fn(async () => ({ organization: "org-new" })),
		hosted: vi.fn(async () => []),
		deleteHosted: vi.fn(async () => null),
		removeMember: vi.fn(async () => ({
			reply: { reply: "done" },
			keyUse: "own",
		})),
		leave: vi.fn(async () => null),
		phones: vi.fn(async () => []),
		forgettable: vi.fn(async () => []),
		forget: vi.fn(async () => null),
		space: vi.fn(async () => ({})),
		freeze: vi.fn(async () => null),
		unfreeze: vi.fn(async () => null),
		...overrides,
	};
}

const draft = { name: "Harbor", displayName: "Ada", clientId: "c-1" };

describe("readHosted", () => {
	it("marks only an explicit restriction from the host, even for identical names", () => {
		const workspace = { organization: "org-a", name: "Harbor", state: "active", founded: true };
		const ordinary = { id: "org-a", name: "Harbor", state: "active", created: true };
		expect(readHosted([{ ...workspace, agentQuestions: true }])).toEqual([
			{ ...ordinary, agentQuestions: true },
		]);
		for (const agentQuestions of [undefined, false, 1, "true"]) {
			expect(readHosted([{ ...workspace, agentQuestions }])).toEqual([ordinary]);
		}
	});

	it("reads the hub's list, by what this device founded, and leaves out what does not read", () => {
		expect(
			readHosted([
				{
					organization: "org-a",
					name: "Harbor",
					state: "active",
					founded: true,
				},
				{ organization: "org-b", name: "", state: "frozen", founded: false },
				{ organization: "org-c", name: "Pier", state: "unavailable" },
				{ organization: "org-d", name: "Quay", state: "unsealed" },
				{ name: "No id", state: "active" },
			]),
		).toEqual([
			{ id: "org-a", name: "Harbor", state: "active", created: true },
			// One the hub gives no name is said to have none.
			{ id: "org-b", name: t("team.workspace.unnamed"), state: "frozen", created: false },
			{ id: "org-c", name: "Pier", state: "unavailable", created: false },
		]);
		expect(readHosted(null)).toEqual([]);
	});
});

describe("readPhones", () => {
	it("reads the phones the hub lists", () => {
		expect(
			readPhones([
				{ device_id: "dev-1", label: "Ada's phone" },
				{ label: "no id" },
			]),
		).toEqual([{ id: "dev-1", label: "Ada's phone" }]);
	});
});

function workspace(people: TeamPrincipal[], manages = true): WorkspaceState {
	const held = emptyWorkspace({
		id: "org-1",
		principal: "prn-ada",
		name: "Harbor",
		manages,
	});
	return {
		...held,
		people: new Map(people.map((person) => [person.id, person])),
	};
}

describe("flowsWorkspaces", () => {
	it("gives each workspace its people from the log, with this person's role", () => {
		const held = workspace([
			{
				kind: "person",
				id: "prn-ada",
				name: "Ada",
				handle: "ada",
				role: "owner",
			},
			{
				kind: "person",
				id: "prn-theo",
				name: "Theo",
				handle: "theo",
				role: "member",
			},
			{
				kind: "agent",
				id: "prn-bot",
				name: "Bot",
				handle: "bot",
				owner: "prn-ada",
			},
		]);
		expect(flowsWorkspaces(new Map([["org-1", held]]))).toEqual([
			{
				id: "org-1",
				name: "Harbor",
				role: "owner",
				manages: true,
				members: [
					{
						principal: "prn-ada",
						displayName: "Ada",
						handle: "ada",
						role: "owner",
						you: true,
					},
					{
						principal: "prn-theo",
						displayName: "Theo",
						handle: "theo",
						role: "member",
						you: false,
					},
				],
			},
		]);
	});

	it("shows nobody, and this person as a member, until the log was read", () => {
		const [shown] = flowsWorkspaces(new Map([["org-1", workspace([], false)]]));
		expect(shown).toMatchObject({
			role: "member",
			manages: false,
			members: [],
		});
	});

	it("names a workspace by its record, else as this computer's hub does, and never by its id", () => {
		const named = (name: string | undefined, hosted?: string) => {
			const held = workspace([], false);
			const [shown] = flowsWorkspaces(
				new Map([["org-1", { ...held, workspace: { ...held.workspace, name } }]]),
				hosted ? [{ id: "org-1", name: hosted, state: "active", created: true }] : [],
			);
			return shown.name;
		};
		expect(named("Harbor", "Renamed")).toBe("Harbor");
		expect(named(undefined, "Harbor")).toBe("Harbor");
		expect(named(undefined)).toBe(t("team.workspace.unnamed"));
	});

	it("leaves out the person's personal workspace, which nobody else comes into", () => {
		const team = workspace([]);
		const personal = emptyWorkspace({ id: "org-mine", principal: "prn-ada", personal: true, manages: true });
		const shown = flowsWorkspaces(new Map([["org-mine", personal], ["org-1", team]]));
		expect(shown.map((each) => each.id)).toEqual(["org-1"]);
	});
});

describe("createWorkspaceHalf", () => {
	it("founds a workspace natively, then reads the workspaces and the hosted list again", async () => {
		const made = calls({
			hosted: vi.fn(async () => [
				{
					organization: "org-new",
					name: "Harbor",
					state: "active",
					founded: true,
				},
			]),
			phones: vi.fn(async () => [{ device_id: "dev-1", label: "Phone" }]),
		});
		const changed = vi.fn();
		const half = createWorkspaceHalf(made, changed);
		expect(await half.actions.create(draft)).toEqual({
			taken: true,
			organization: "org-new",
		});
		expect(made.create).toHaveBeenCalledWith("Harbor", "Ada");
		expect(changed).toHaveBeenCalledOnce();
		await vi.waitFor(() =>
			expect(half.getSnapshot()).toEqual({
				hosting: { available: true, phones: [{ id: "dev-1", label: "Phone" }] },
				hosted: [
					{ id: "org-new", name: "Harbor", state: "active", created: true },
				],
				hostedRead: true,
				forgettable: new Map(),
			}),
		);
	});

	it("requires native support to found a workspace for agent questions", async () => {
		const made = calls();
		const half = createWorkspaceHalf(made, vi.fn());
		await half.actions.create({ ...draft, agentQuestions: true });
		expect(made.create).toHaveBeenCalledWith({ agentQuestions: "Harbor" }, "Ada");
	});

	it("tells why a founding was not done, and reads nothing again", async () => {
		const made = calls({
			create: vi.fn(async () => {
				throw { code: "team_hosting_failed", because: "route" };
			}),
		});
		const changed = vi.fn();
		const half = createWorkspaceHalf(made, changed);
		expect(await half.actions.create(draft)).toEqual({
			taken: false,
			notice: { reason: "hosting.route" },
		});
		expect(changed).not.toHaveBeenCalled();
		expect(made.hosted).not.toHaveBeenCalled();
	});

	it("removes a member and leaves through the team plugin's calls", async () => {
		const made = calls();
		const changed = vi.fn();
		const half = createWorkspaceHalf(made, changed);
		expect(await half.actions.removeMember("org-1", "prn-theo")).toEqual({
			taken: true,
		});
		expect(made.removeMember).toHaveBeenCalledWith("org-1", "prn-theo");
		expect(await half.actions.leave("org-1")).toEqual({ taken: true });
		expect(made.leave).toHaveBeenCalledWith("org-1");
		expect(changed).toHaveBeenCalledTimes(2);
	});

	it("tells a delete the person did not confirm as such", async () => {
		const made = calls({
			deleteHosted: vi.fn(async () => {
				throw { code: "team_not_confirmed", because: "cancelled" };
			}),
		});
		const half = createWorkspaceHalf(made, vi.fn());
		expect(await half.actions.deleteHosted("org-1")).toEqual({
			taken: false,
			notice: { reason: "presence.cancelled" },
		});
	});

	it("reads which workspaces this device may forget and why, and forgets one natively", async () => {
		const made = calls({
			forgettable: vi.fn(async () => [
				{ organization: "org-old", because: "silent", sinceMs: 1_000 },
				{ organization: "org-moved", because: "hosted_elsewhere" },
				{ organization: "org-odd", because: "silent" },
				{ organization: "org-far", because: "silent", sinceMs: 8.64e15 + 1 },
				{ organization: "org-new", because: "something_newer" },
				"org-bare",
				7,
			]),
		});
		const changed = vi.fn();
		const half = createWorkspaceHalf(made, changed);
		await half.actions.readHosting();
		expect([...half.getSnapshot().forgettable]).toEqual([
			["org-old", { because: "silent", sinceMs: 1_000 }],
			["org-moved", { because: "hosted_elsewhere" }],
		]);
		expect(await half.actions.forget("org-old")).toEqual({ taken: true });
		expect(made.forget).toHaveBeenCalledWith("org-old");
		expect(changed).toHaveBeenCalledOnce();
	});

	it("reads what may be forgotten again after a forget was refused", async () => {
		const made = calls({
			forget: vi.fn(async () => {
				throw { code: "team_not_allowed" };
			}),
		});
		const half = createWorkspaceHalf(made, vi.fn());
		expect(await half.actions.forget("org-old")).toEqual({
			taken: false,
			notice: { reason: "not_allowed" },
		});
		await vi.waitFor(() => expect(made.forgettable).toHaveBeenCalledOnce());
	});

	it("says why this computer can't host before Create, as the hub says it or a founding answered it", async () => {
		const route = createWorkspaceHalf(
			calls({ space: vi.fn(async () => ({ hosting: "route" })) }),
			vi.fn(),
		);
		await route.refresh();
		expect(route.getSnapshot().hosting).toEqual({
			available: false,
			reason: "hosting.route",
		});
		const learned = createWorkspaceHalf(
			calls({
				create: vi.fn(async () => {
					throw { code: "team_hosting_failed", because: "full" };
				}),
			}),
			vi.fn(),
		);
		await learned.actions.create(draft);
		expect(learned.getSnapshot().hosting).toEqual({
			available: false,
			reason: "hosting.full",
		});
	});

	it("freezes and unfreezes through this computer's hub, and reads the hosted list again", async () => {
		const made = calls();
		const half = createWorkspaceHalf(made, vi.fn());
		expect(await half.actions.freeze("org-1")).toEqual({ taken: true });
		expect(made.freeze).toHaveBeenCalledWith("org-1");
		expect(await half.actions.unfreeze("org-1")).toEqual({ taken: true });
		expect(made.unfreeze).toHaveBeenCalledWith("org-1");
		await vi.waitFor(() => expect(made.hosted).toHaveBeenCalledTimes(2));
	});

	it("lands only the newest reading of the hosted list", async () => {
		let answer: (value: unknown) => void = () => {};
		const first = new Promise((resolve) => {
			answer = resolve;
		});
		const hosted = vi
			.fn<TeamWorkspaceCalls["hosted"]>()
			.mockReturnValueOnce(first)
			.mockResolvedValueOnce([
				{ organization: "org-b", name: "Dock", state: "active", founded: true },
			]);
		const half = createWorkspaceHalf(calls({ hosted }), vi.fn());
		const older = half.refresh();
		await half.refresh();
		answer([
			{ organization: "org-a", name: "Harbor", state: "active", founded: true },
		]);
		await older;
		expect(half.getSnapshot().hosted.map((each) => each.id)).toEqual(["org-b"]);
	});
});
