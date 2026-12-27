// @vitest-environment jsdom

import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	within,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { PhoneConnectionNotice } from "@/components/settings/PhoneConnectionNotice";
import { TeamFlowsProvider } from "@/components/team/flows/TeamFlowsContext";
import { TeamWorkspacesSettings } from "@/components/team/flows/TeamWorkspacesSettings";
import { useTeamFlowsView } from "@/lib/team/flows/flowsViewStore";
import { listOf, t } from "@/lib/i18n";
import type {
	TeamFlowsActions,
	TeamFlowsSnapshot,
	TeamMember,
	TeamWorkspace,
} from "@/lib/team/flows/flowsModel";

vi.mock("@/lib/ipc", () => ({ hubHostAct: vi.fn(async () => {}) }));

const space = vi.hoisted(() => ({
	says: undefined as { offered: boolean; link: boolean; hosted: number } | undefined,
	turn: vi.fn(async (_on: boolean): Promise<unknown> => ({ taken: true })),
	personal: undefined as { offered: boolean; on: boolean; unavailable?: boolean } | undefined,
	turnPersonal: vi.fn(async (_on: boolean): Promise<unknown> => ({ taken: true })),
}));
vi.mock("@/components/team/TeamSpaceRoot", () => ({
	useTeamSpace: () => space.says,
	usePersonalSpace: () => space.personal,
}));
vi.mock("@/lib/team/teamSpace", () => ({ teamSpace: { turn: space.turn } }));
vi.mock("@/lib/team/personalSpace", () => ({ personalSpace: { turn: space.turnPersonal } }));

const onClose = vi.fn();

afterEach(() => {
	cleanup();
	vi.clearAllMocks();
	useTeamFlowsView.setState({ dialog: null, held: null });
	space.says = undefined;
	space.personal = undefined;
});

const TAKEN = { taken: true } as const;

const member = (
	principal: string,
	displayName: string,
	role: TeamMember["role"],
	you = false,
): TeamMember => ({
	principal,
	displayName,
	handle: principal,
	role,
	you,
});

const HARBOR: TeamWorkspace = {
	id: "o-harbor",
	name: "Harbor",
	role: "owner",
	manages: true,
	members: [
		member("theo", "Theo", "member"),
		member("mina", "Mina", "owner", true),
		member("ada", "Ada", "owner"),
	],
};

function snapshot(extra: Partial<TeamFlowsSnapshot> = {}): TeamFlowsSnapshot {
	return {
		hosting: { available: true, phones: [] },
		invites: new Map(),
		waiting: new Map(),
		joins: [],
		workspaces: [HARBOR],
		hosted: [
			{ id: "o-harbor", name: "Harbor", state: "active", created: true },
		],
		...extra,
	};
}

function actions(): TeamFlowsActions {
	return {
		create: vi.fn(),
		invite: vi.fn(),
		cancelInvite: vi.fn(),
		admit: vi.fn(),
		refuse: vi.fn(),
		readLink: vi.fn(),
		join: vi.fn(),
		confirmMatch: vi.fn(),
		cancelJoin: vi.fn(),
		dismissJoin: vi.fn(),
		removeMember: vi.fn(async () => TAKEN),
		leave: vi.fn(async () => TAKEN),
		freeze: vi.fn(async () => TAKEN),
		unfreeze: vi.fn(async () => TAKEN),
		deleteHosted: vi.fn(async () => TAKEN),
		forget: vi.fn(async () => TAKEN),
		readHosting: vi.fn(async () => {}),
	};
}

function show(given = snapshot(), acts = actions()) {
	render(
		<TeamFlowsProvider source={{ snapshot: given, actions: acts }}>
			<TeamWorkspacesSettings onClose={onClose} />
		</TeamFlowsProvider>,
	);
	return acts;
}

const section = (name: string) => screen.getByRole("region", { name });

describe("Settings → Workspaces", () => {
	it("lists the people in a workspace from its log, this person first, then owners", () => {
		show();
		const people = within(section("Harbor"))
			.getAllByRole("listitem")
			.map((row) => row.textContent ?? "");
		expect(people[0]).toContain("Mina");
		expect(people[1]).toContain("Ada");
		expect(people[2]).toContain("Theo");
	});

	it("lets an owner remove someone else after asking in place, never themselves", async () => {
		const acts = show();
		const rows = within(section("Harbor")).getAllByRole("listitem");
		expect(
			within(rows[0]).queryByRole("button", {
				name: t("team.flows.settings.remove"),
			}),
		).toBeNull();
		fireEvent.click(
			within(rows[2]).getByRole("button", {
				name: t("team.flows.settings.remove"),
			}),
		);
		expect(acts.removeMember).not.toHaveBeenCalled();
		const asked = screen.getByRole("alertdialog", {
			name: t("team.flows.settings.removeQuestion", { name: "Theo" }),
		});
		await act(async () => {
			fireEvent.click(
				within(asked).getByRole("button", {
					name: t("team.flows.settings.remove"),
				}),
			);
		});
		expect(acts.removeMember).toHaveBeenCalledWith("o-harbor", "theo");
	});

	it("offers no management where this build cannot sign it, and says so", () => {
		show(snapshot({ workspaces: [{ ...HARBOR, manages: false }], hosted: [] }));
		expect(
			screen.queryByRole("button", { name: t("team.flows.settings.remove") }),
		).toBeNull();
		expect(screen.getByText(t("team.flows.settings.readOnly"))).toBeTruthy();
		expect(
			screen.getByRole("button", { name: t("team.flows.settings.leave") }),
		).toBeTruthy();
	});

	it("asks before deleting a hosted workspace, then deletes it without a key", async () => {
		const acts = show();
		fireEvent.click(
			within(section("Harbor")).getByRole("button", {
				name: t("team.flows.settings.delete"),
			}),
		);
		const asked = screen.getByRole("alertdialog", {
			name: t("team.flows.settings.deleteQuestion", { name: "Harbor" }),
		});
		await act(async () => {
			fireEvent.click(
				within(asked).getByRole("button", {
					name: t("team.flows.settings.delete"),
				}),
			);
		});
		expect(acts.deleteHosted).toHaveBeenCalledWith("o-harbor");
	});

	it("offers to forget a workspace here only once this device can't manage it, after asking in place", async () => {
		show();
		expect(
			within(section("Harbor")).queryByRole("button", {
				name: t("team.flows.settings.forget"),
			}),
		).toBeNull();
		cleanup();
		const acts = show(
			snapshot({ workspaces: [{ ...HARBOR, stranded: { because: "hosted_elsewhere" } }] }),
		);
		// What the hub says was read again as the page opened.
		expect(acts.readHosting).toHaveBeenCalledOnce();
		// Why it is offered, in the workspace's facts.
		expect(within(section("Harbor")).getByText(new RegExp(t("team.flows.settings.hostedElsewhere")))).toBeTruthy();
		fireEvent.click(
			within(section("Harbor")).getByRole("button", {
				name: t("team.flows.settings.forget"),
			}),
		);
		const asked = screen.getByRole("alertdialog", {
			name: t("team.flows.settings.forgetQuestion", { name: "Harbor" }),
		});
		await act(async () => {
			fireEvent.click(
				within(asked).getByRole("button", {
					name: t("team.flows.settings.forget"),
				}),
			);
		});
		expect(acts.forget).toHaveBeenCalledWith("o-harbor");
		expect(acts.deleteHosted).not.toHaveBeenCalled();
	});

	it("unfreezes at once for an owner who can manage, and not for anyone else", async () => {
		const frozen = {
			id: "o-harbor",
			name: "Harbor",
			state: "frozen" as const,
			created: true,
		};
		const acts = show(snapshot({ hosted: [frozen] }));
		await act(async () => {
			fireEvent.click(
				screen.getByRole("button", { name: t("team.flows.settings.unfreeze") }),
			);
		});
		expect(acts.unfreeze).toHaveBeenCalledWith("o-harbor");
		cleanup();
		show(
			snapshot({
				workspaces: [{ ...HARBOR, role: "member" }],
				hosted: [frozen],
			}),
		);
		expect(
			screen.queryByRole("button", { name: t("team.flows.settings.unfreeze") }),
		).toBeNull();
	});

	it("marks a hosted workspace this app did not create, and offers freeze and delete for it", () => {
		show(
			snapshot({
				workspaces: [],
				hosted: [
					{ id: "o-old", name: "Old team", state: "active", created: false },
				],
			}),
		);
		const old = section("Old team");
		expect(
			within(old).getByText(
				t("team.flows.settings.stranger", { name: "Old team" }),
			),
		).toBeTruthy();
		expect(
			within(old).getByRole("button", {
				name: t("team.flows.settings.freeze"),
			}),
		).toBeTruthy();
		expect(
			within(old).queryByRole("button", {
				name: t("team.flows.settings.leave"),
			}),
		).toBeNull();
	});

	it("never offers Leave to the only owner, and says why", () => {
		show(
			snapshot({
				workspaces: [
					{ ...HARBOR, members: [member("mina", "Mina", "owner", true)] },
				],
			}),
		);
		expect(
			screen.queryByRole("button", { name: t("team.flows.settings.leave") }),
		).toBeNull();
		expect(screen.getByText(t("team.flows.settings.soleOwner"))).toBeTruthy();
		// The remedy is beside it: an owner invite, after Settings closes.
		fireEvent.click(
			screen.getByRole("button", { name: t("team.flows.created.inviteOwner") }),
		);
		expect(onClose).toHaveBeenCalledOnce();
		expect(useTeamFlowsView.getState().dialog).toEqual({
			kind: "invite",
			organization: "o-harbor",
			role: "owner",
		});
	});

	it("offers no owner invite where this app cannot sign it", () => {
		show(
			snapshot({
				workspaces: [
					{
						...HARBOR,
						manages: false,
						members: [member("mina", "Mina", "owner", true)],
					},
				],
			}),
		);
		expect(screen.getByText(t("team.flows.settings.soleOwner"))).toBeTruthy();
		expect(
			screen.queryByRole("button", {
				name: t("team.flows.created.inviteOwner"),
			}),
		).toBeNull();
	});

	it("drops a question whose action is no longer offered, so it cannot be confirmed", () => {
		const acts = actions();
		const { rerender } = render(
			<TeamFlowsProvider source={{ snapshot: snapshot(), actions: acts }}>
				<TeamWorkspacesSettings onClose={onClose} />
			</TeamFlowsProvider>,
		);
		fireEvent.click(
			screen.getByRole("button", { name: t("team.flows.settings.freeze") }),
		);
		expect(screen.getByRole("alertdialog")).toBeTruthy();
		rerender(
			<TeamFlowsProvider
				source={{
					snapshot: snapshot({
						hosted: [
							{
								id: "o-harbor",
								name: "Harbor",
								state: "frozen",
								created: true,
							},
						],
					}),
					actions: acts,
				}}
			>
				<TeamWorkspacesSettings onClose={onClose} />
			</TeamFlowsProvider>,
		);
		expect(screen.queryByRole("alertdialog")).toBeNull();
		expect(acts.freeze).not.toHaveBeenCalled();
	});

	it("forgets a question that stopped standing, so it never comes back by itself", () => {
		const acts = actions();
		const frozen = {
			id: "o-harbor",
			name: "Harbor",
			state: "frozen" as const,
			created: true,
		};
		const at = (given: TeamFlowsSnapshot) => (
			<TeamFlowsProvider source={{ snapshot: given, actions: acts }}>
				<TeamWorkspacesSettings onClose={onClose} />
			</TeamFlowsProvider>
		);
		const { rerender } = render(at(snapshot()));
		fireEvent.click(
			screen.getByRole("button", { name: t("team.flows.settings.freeze") }),
		);
		rerender(at(snapshot({ hosted: [frozen] })));
		rerender(at(snapshot()));
		expect(screen.queryByRole("alertdialog")).toBeNull();
	});

	it("keeps the question being answered while its request runs, whatever else changes", async () => {
		const acts = actions();
		acts.leave = vi.fn(() => new Promise<never>(() => {}));
		const at = (given: TeamFlowsSnapshot) => (
			<TeamFlowsProvider source={{ snapshot: given, actions: acts }}>
				<TeamWorkspacesSettings onClose={onClose} />
			</TeamFlowsProvider>
		);
		const { rerender } = render(at(snapshot()));
		fireEvent.click(
			screen.getByRole("button", { name: t("team.flows.settings.leave") }),
		);
		await act(async () => {
			fireEvent.click(
				within(screen.getByRole("alertdialog")).getByRole("button", {
					name: t("team.flows.settings.leave"),
				}),
			);
		});
		rerender(
			at(
				snapshot({
					hosted: [
						{ id: "o-harbor", name: "Harbor", state: "frozen", created: true },
					],
				}),
			),
		);
		expect(
			screen.getByRole("alertdialog", {
				name: t("team.flows.settings.leaveQuestion", { name: "Harbor" }),
			}),
		).toBeTruthy();
	});

	it("keeps a removal being answered even when its member leaves the list meanwhile", async () => {
		const acts = actions();
		acts.removeMember = vi.fn(() => new Promise<never>(() => {}));
		const at = (given: TeamFlowsSnapshot) => (
			<TeamFlowsProvider source={{ snapshot: given, actions: acts }}>
				<TeamWorkspacesSettings onClose={onClose} />
			</TeamFlowsProvider>
		);
		const { rerender } = render(at(snapshot()));
		const theo = within(section("Harbor")).getAllByRole("listitem")[2];
		fireEvent.click(
			within(theo).getByRole("button", {
				name: t("team.flows.settings.remove"),
			}),
		);
		await act(async () => {
			fireEvent.click(
				within(screen.getByRole("alertdialog")).getByRole("button", {
					name: t("team.flows.settings.remove"),
				}),
			);
		});
		const without = {
			...HARBOR,
			members: HARBOR.members.filter((each) => each.principal !== "theo"),
		};
		rerender(at(snapshot({ workspaces: [without] })));
		expect(
			screen.getByRole("alertdialog", {
				name: t("team.flows.settings.removeQuestion", { name: "Theo" }),
			}),
		).toBeTruthy();
	});

	it("sends one membership request at a time in a workspace", async () => {
		const acts = actions();
		acts.leave = vi.fn(() => new Promise<never>(() => {}));
		show(snapshot(), acts);
		fireEvent.click(
			screen.getByRole("button", { name: t("team.flows.settings.leave") }),
		);
		await act(async () => {
			fireEvent.click(
				within(screen.getByRole("alertdialog")).getByRole("button", {
					name: t("team.flows.settings.leave"),
				}),
			);
		});
		for (const remove of screen.getAllByRole("button", {
			name: t("team.flows.settings.remove"),
		}))
			expect((remove as HTMLButtonElement).disabled).toBe(true);
	});

	it("says why the host refused, in place", async () => {
		const acts = actions();
		acts.leave = vi.fn(async () => ({
			taken: false as const,
			notice: { reason: "invalid_entry.last_owner" },
		}));
		show(snapshot(), acts);
		fireEvent.click(
			screen.getByRole("button", { name: t("team.flows.settings.leave") }),
		);
		await act(async () => {
			fireEvent.click(
				within(screen.getByRole("alertdialog")).getByRole("button", {
					name: t("team.flows.settings.leave"),
				}),
			);
		});
		expect(screen.getByText(t("team.notice.lastOwner"))).toBeTruthy();
	});

	it("says a host that hasn't answered for a week may have gone back to an older copy", () => {
		show(snapshot({ workspaces: [{ ...HARBOR, stranded: { because: "silent", sinceMs: 1 } }] }));
		expect(within(section("Harbor")).getByText(t("team.flows.settings.maybeRestored"))).toBeTruthy();
		cleanup();
		show(snapshot({ workspaces: [{ ...HARBOR, stranded: { because: "hosted_elsewhere" } }] }));
		expect(within(section("Harbor")).queryByText(t("team.flows.settings.maybeRestored"))).toBeNull();
	});
});

describe("Settings → Mobile's Start over", () => {
	const broken = { cause: "broken" as const, reason: "x" };

	it("warns that teammates lose a workspace this computer hosts", () => {
		render(
			<TeamFlowsProvider source={{ snapshot: snapshot(), actions: actions() }}>
				<PhoneConnectionNotice notice={broken} />
			</TeamFlowsProvider>,
		);
		fireEvent.click(
			screen.getByRole("button", {
				name: t("settings.mobile.connection.startOver"),
			}),
		);
		// Read with the description, so assistive tech says it too.
		const describedBy =
			screen.getByRole("dialog").getAttribute("aria-describedby") ?? "";
		expect(document.getElementById(describedBy)?.textContent).toContain(
			t("team.flows.hosting.startOver", { names: "Harbor" }),
		);
	});

	it("offers to create or join a workspace where there is none yet, the only way in", () => {
		show(snapshot({ workspaces: [], hosted: [] }));
		expect(screen.getByText(t("team.flows.settings.empty"))).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: t("team.flows.start.create") }));
		// Settings closes first: the flow is a dialog of its own.
		expect(onClose).toHaveBeenCalled();
		expect(useTeamFlowsView.getState().dialog).toMatchObject({ kind: "create" });
		fireEvent.click(screen.getByRole("button", { name: t("team.flows.start.join") }));
		expect(useTeamFlowsView.getState().dialog).toMatchObject({ kind: "join" });
	});

	it("says nothing more where no team source is mounted or nothing is hosted", () => {
		render(<PhoneConnectionNotice notice={broken} />);
		fireEvent.click(
			screen.getByRole("button", {
				name: t("settings.mobile.connection.startOver"),
			}),
		);
		expect(
			screen.getByText(t("settings.mobile.connection.startOverDescription")),
		).toBeTruthy();
		expect(screen.queryByText(/Harbor/)).toBeNull();
	});
});

describe("team chat's switch", () => {
	const on = { offered: true, link: true, hosted: 1 };
	const off = { offered: true, link: false, hosted: 1 };
	const toggle = () => screen.getByRole("switch", { name: t("team.space.title") });
	const nobody = (extra: Partial<TeamFlowsSnapshot> = {}) => snapshot({ workspaces: [], hosted: [], ...extra });

	it("is not there where this computer is not offered it", () => {
		space.says = { offered: false, link: true, hosted: 1 };
		show();
		expect(screen.queryByRole("switch")).toBeNull();
		expect(section("Harbor")).toBeTruthy();
	});

	it("turns on with one press, and offers no way in before", async () => {
		space.says = { ...off, hosted: 0 };
		show(nobody());
		expect(toggle().getAttribute("aria-checked")).toBe("false");
		expect(screen.getByText(t("team.space.descriptionNone"))).toBeTruthy();
		expect(screen.queryByRole("button", { name: t("team.flows.start.create") })).toBeNull();
		await act(async () => {
			fireEvent.click(toggle());
		});
		expect(space.turn).toHaveBeenCalledWith(true);
	});

	it("shows the switch before the workspaces are listed", () => {
		space.says = off;
		render(
			<TeamFlowsProvider source={null}>
				<TeamWorkspacesSettings onClose={onClose} />
			</TeamFlowsProvider>,
		);
		expect(toggle()).toBeTruthy();
	});

	it("asks before turning off only where members would lose their way in", async () => {
		space.says = { ...on, hosted: 0 };
		show(nobody());
		await act(async () => {
			fireEvent.click(toggle());
		});
		expect(space.turn).toHaveBeenCalledWith(false);
		cleanup();
		space.turn.mockClear();

		space.says = on;
		show(
			snapshot({
				hosted: [
					{ id: "o-harbor", name: "Harbor", state: "active", created: true },
					{ id: "o-pier", name: "Pier", state: "frozen", created: true },
					// Nobody reaches one the hub can't open now.
					{ id: "o-dock", name: "Dock", state: "unavailable", created: true },
				],
			}),
		);
		// With a workspace, the first sentence is enough.
		expect(screen.getByText(t("team.space.description"))).toBeTruthy();
		const question = t("team.space.offQuestion", { names: listOf(["Harbor", "Pier"]) });
		fireEvent.click(toggle());
		expect(space.turn).not.toHaveBeenCalled();
		const asked = screen.getByRole("alertdialog", { name: question });
		// The row stays, and asks where it described itself.
		expect(within(asked).getByText(t("team.space.title"))).toBeTruthy();
		expect(within(asked).getByText(question)).toBeTruthy();
		expect(screen.queryByText(t("team.space.description"))).toBeNull();
		const turnOff = () => screen.getByRole("button", { name: t("team.space.turnOff") });
		expect(document.activeElement).toBe(turnOff());
		fireEvent.keyDown(asked, { key: "Escape" });
		expect(document.activeElement).toBe(toggle());
		expect(space.turn).not.toHaveBeenCalled();
		fireEvent.click(toggle());
		await act(async () => {
			fireEvent.click(turnOff());
		});
		expect(space.turn).toHaveBeenCalledWith(false);
	});

	it("says why it was not turned, and stays where it was", async () => {
		space.says = { ...off, hosted: 0 };
		space.turn.mockResolvedValueOnce({ taken: false, notice: { reason: "unavailable" } });
		show(nobody());
		await act(async () => {
			fireEvent.click(toggle());
		});
		expect(screen.getByRole("status").textContent).toContain(t("team.notice.unavailable"));
		expect(toggle().getAttribute("aria-checked")).toBe("false");
	});

	it("keeps paused workspaces listed, with only what needs no host", () => {
		space.says = off;
		// As the paused client gives them: nobody's people or role is read.
		show(snapshot({ workspaces: [{ ...HARBOR, role: "member", members: [] }] }));
		const harbor = within(section("Harbor"));
		expect(harbor.getByText(new RegExp(`^${t("team.space.paused")}`))).toBeTruthy();
		expect(harbor.queryByText(new RegExp(t("team.flows.role.member")))).toBeNull();
		expect(harbor.queryByRole("list")).toBeNull();
		expect(harbor.getAllByRole("button").map((button) => button.textContent)).toEqual([
			t("team.flows.settings.freeze"),
			t("team.flows.settings.delete"),
		]);
	});
});

describe("the personal workspace's switch", () => {
	const toggle = () => screen.getByRole("switch", { name: t("team.personal.channelsTab") });

	it("is there only where this computer's backend has one, and apart from team chat's", () => {
		space.personal = { offered: false, on: false };
		show();
		expect(screen.queryByRole("switch", { name: t("team.personal.channelsTab") })).toBeNull();
		expect(screen.getByText(t("team.flows.settings.description"))).toBeTruthy();
		cleanup();

		// Above team chat's, whose team workspaces then follow it; the page
		// says it holds both.
		space.says = { offered: true, link: false, hosted: 0 };
		space.personal = { offered: true, on: true };
		show();
		const [first, second] = screen.getAllByRole("switch");
		expect(first).toBe(toggle());
		expect(second).toBe(screen.getByRole("switch", { name: t("team.space.title") }));
		expect(screen.getByText(t("team.flows.settings.descriptionPersonal"))).toBeTruthy();
		cleanup();

		// Team chat is not offered here; the personal workspace needs none of it.
		space.says = { offered: false, link: false, hosted: 0 };
		space.personal = { offered: true, on: false };
		render(
			<TeamFlowsProvider source={null}>
				<TeamWorkspacesSettings onClose={onClose} />
			</TeamFlowsProvider>,
		);
		expect(toggle().getAttribute("aria-checked")).toBe("false");
		expect(screen.getByText(t("team.personal.channelsTabDescription"))).toBeTruthy();
		expect(screen.queryByRole("switch", { name: t("team.space.title") })).toBeNull();
	});

	it("turns on and off with one press each: off keeps what is in it, so it asks nothing", async () => {
		space.personal = { offered: true, on: false };
		show();
		await act(async () => {
			fireEvent.click(toggle());
		});
		expect(space.turnPersonal).toHaveBeenCalledWith(true);
		expect(space.turn).not.toHaveBeenCalled();
		cleanup();

		space.personal = { offered: true, on: true };
		show();
		await act(async () => {
			fireEvent.click(toggle());
		});
		expect(space.turnPersonal).toHaveBeenLastCalledWith(false);
		expect(screen.queryByRole("alertdialog")).toBeNull();
	});

	it("says it is off but not saved, and offers to save it again", async () => {
		space.personal = { offered: true, on: true };
		let answer: (outcome: unknown) => void = () => {};
		space.turnPersonal.mockImplementationOnce(
			() =>
				new Promise((done) => {
					answer = done;
				}),
		);
		const page = () => (
			<TeamFlowsProvider source={null}>
				<TeamWorkspacesSettings onClose={onClose} />
			</TeamFlowsProvider>
		);
		const { rerender } = render(page());
		await act(async () => {
			fireEvent.click(toggle());
		});
		// As the source has it before it answers: off all the same.
		space.personal = { offered: true, on: false };
		rerender(page());
		await act(async () => {
			answer({ taken: false, notice: { reason: "hosting.personal_switch_off" } });
		});
		expect(screen.getByRole("status").textContent).toContain(t("team.notice.personalSwitchOff"));
		expect(toggle().getAttribute("aria-checked")).toBe("false");
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: t("common.retry") }));
		});
		expect(space.turnPersonal).toHaveBeenLastCalledWith(false);
	});

	it("says so where it is on and could not be opened", () => {
		space.personal = { offered: true, on: true, unavailable: true };
		show();
		expect(screen.getByRole("status").textContent).toContain(t("team.notice.hostingStorage"));
	});
});
