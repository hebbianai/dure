// @vitest-environment jsdom
//
// Team chat's switch through the window's real root, store and screens: only
// the app's native half is scripted, as hub/commands.rs answers.

import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ invoke: vi.fn(), heard: [] as ((event: unknown) => void)[] }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke, Channel: class {} }));
vi.mock("@tauri-apps/api/event", () => ({
	listen: vi.fn(async (_name: string, told: (event: unknown) => void) => {
		mocks.heard.push(told);
		return () => {};
	}),
}));

class NoResize {
	observe() {}
	unobserve() {}
	disconnect() {}
}

// Each test loads the window anew. The first load is slow on a busy machine,
// and no test's own.
beforeAll(async () => {
	await import("@/components/team/TeamSpaceRoot");
	await import("@/components/team/flows/TeamFlowsEntry");
	await import("@/components/team/flows/TeamWorkspacesSettings");
}, 60_000);

beforeEach(() => {
	vi.stubGlobal("ResizeObserver", NoResize);
	vi.resetModules();
	mocks.heard.length = 0;
	mocks.invoke.mockReset();
});
afterEach(cleanup);

const settled = (ms = 30) => act(async () => void (await new Promise((done) => setTimeout(done, ms))));
const gate = () => {
	let open = () => {};
	const passed = new Promise<void>((done) => {
		open = done;
	});
	return { passed, open };
};

/** This computer's backend, and what this device keeps. */
function computer(first: { on: boolean; joined?: boolean; hosts?: boolean }) {
	const { joined = true, hosts = false } = first;
	/** Every window hears how the switch stands (`hub/team_switch.rs`). */
	const tell = () => {
		for (const told of mocks.heard) told({ payload: { offered: true, on: state.on } });
	};
	const state = {
		on: first.on,
		joined,
		/** Holds an answer back until it opens. */
		hold: {} as Record<string, Promise<void> | undefined>,
		/** Whether the backend can save what it is told. */
		saves: true,
		/** The backend can't be reached to turn it. */
		unreachable: false,
		/** The turn is done, and its answer never comes. */
		answerLost: false,
		/** How many times this device's records can't be read first. */
		unreadable: 0,
		listFails: false,
		turns: [] as boolean[],
		/** Another window, or the CLI once this app heard of it. */
		turnedElsewhere(on: boolean) {
			state.on = on;
			tell();
		},
	};
	mocks.invoke.mockImplementation(async (command: string, args?: { on?: boolean }) => {
		const says = { offered: true, link: state.on, hosted: hosts ? 1 : 0 };
		await state.hold[command];
		switch (command) {
			case "hub_team_space":
				return says;
			case "hub_team_link":
				state.turns.push(args?.on === true);
				if (state.unreachable) throw { code: "team_unreachable" };
				// Off is done also where it can't be saved; on is what was saved.
				state.on = args?.on === true && state.saves;
				tell();
				if (state.answerLost) throw { code: "team_hosting_failed", because: "switch" };
				if (!state.saves) throw { code: "team_hosting_failed", because: args?.on ? "switch" : "switch_off" };
				return undefined;
			case "plugin:team|workspaces":
				if (state.unreadable > 0) {
					state.unreadable -= 1;
					throw { code: "team_unavailable" };
				}
				return state.joined ? [{ id: "org_harbor", name: "Harbor", principal: "prn_mina" }] : [];
			case "hub_team_list":
				if (state.listFails) throw { code: "team_unreachable" };
				return hosts ? [{ organization: "org_harbor", name: "Harbor", state: "active", founded: true }] : [];
			// A backend from before the personal workspace (#2651).
			case "hub_personal":
				throw { code: "team_hosting_failed", because: "update" };
			case "plugin:team|joins":
			case "hub_team_forgettable":
			case "hub_team_trial_workspaces":
			case "hub_devices":
				return [];
			default:
				throw { code: "team_unreachable" };
		}
	});
	return state;
}

function Window({ useChannelsTabShown, tabs, children }: {
	useChannelsTabShown: () => boolean;
	tabs: boolean[];
	children: React.ReactNode;
}) {
	const shown = useChannelsTabShown();
	tabs.push(shown);
	return shown ? children : null;
}

/** The window as App.tsx puts it together: the Channels tab where it shows,
 * and Settings → Workspaces in its dialog. */
async function open({ settings = false, channels = false }: { settings?: boolean; channels?: boolean }) {
	const { TeamSpaceRoot, useChannelsTabShown } = await import("@/components/team/TeamSpaceRoot");
	const { TeamChannelsMainArea, TeamChannelsSidebar } = await import("@/components/team/flows/TeamFlowsEntry");
	const { TeamWorkspacesSettings } = await import("@/components/team/flows/TeamWorkspacesSettings");
	const { Dialog, DialogContent, DialogTitle } = await import("@/components/ui/dialog");
	const { useWindowSidebarStore } = await import("@/lib/sidebar/windowSidebarStore");
	const { listOf, t } = await import("@/lib/i18n");
	useWindowSidebarStore.getState().setTab(channels ? "channels" : "spaces");
	const closed = vi.fn();
	const tabs: boolean[] = [];
	render(
		<TeamSpaceRoot>
			<Window useChannelsTabShown={useChannelsTabShown} tabs={tabs}>
				{channels ? (
					<>
						<TeamChannelsSidebar />
						<TeamChannelsMainArea />
					</>
				) : null}
			</Window>
			{settings && (
				<Dialog open onOpenChange={(next) => !next && closed()}>
					<DialogContent>
						<DialogTitle>Settings</DialogTitle>
						<TeamWorkspacesSettings onClose={closed} />
					</DialogContent>
				</Dialog>
			)}
		</TeamSpaceRoot>,
	);
	await settled();
	const button = (name: string) => screen.queryByRole("button", { name }) as HTMLButtonElement | null;
	const press = (element: Element | null) =>
		act(async () => {
			if (!element) throw new Error("nothing to press");
			fireEvent.click(element);
		});
	return {
		t,
		listOf,
		press,
		button,
		closed,
		/** The stored tab, and whether its button was ever gone since it came. */
		view: () => useWindowSidebarStore.getState().tab,
		tabStayed: () => !tabs.slice(tabs.indexOf(true)).includes(false),
		toggle: () => screen.getByRole("switch") as HTMLButtonElement,
		question: () => screen.queryByRole("alertdialog"),
	};
}

describe("a window on Channels", () => {
	it("stays there when its person turns team chat on, though they host nothing", async () => {
		const here = computer({ on: false });
		const { press, button, t, view, tabStayed } = await open({ channels: true });
		const list = gate();
		here.hold["plugin:team|workspaces"] = list.passed;
		await press(button(t("team.space.turnOn")));
		await settled();
		expect(screen.queryByText(t("team.space.off"))).toBeNull();
		// Nor is it taken for having no workspace meanwhile.
		expect(button(t("team.flows.start.create"))).toBeNull();
		list.open();
		await settled();
		expect(button(t("team.flows.start.create"))).toBeNull();
		expect(view()).toBe("channels");
		expect(tabStayed()).toBe(true);
	});

	it.each([false, true])("stays there when it is turned off elsewhere, and says so (hosting: %s)", async (hosts) => {
		const here = computer({ on: true, hosts });
		const { t, view, tabStayed } = await open({ channels: true });
		await act(async () => here.turnedElsewhere(false));
		await settled();
		expect(view()).toBe("channels");
		expect(tabStayed()).toBe(true);
		expect(screen.getByText(t("team.space.off"))).toBeTruthy();
	});

	it("keeps the tab for a workspace hosted here that this device isn't in", async () => {
		const here = computer({ on: true, joined: false, hosts: true });
		const { view, tabStayed } = await open({ channels: true });
		await act(async () => here.turnedElsewhere(false));
		await settled();
		expect(view()).toBe("channels");
		expect(tabStayed()).toBe(true);
	});

	it.each([false, true])("goes back to Spaces where there is no workspace at all (on: %s)", async (on) => {
		computer({ on, joined: false });
		const { view } = await open({ channels: true });
		expect(view()).toBe("spaces");
	});

	it("reads this device's workspaces again by itself when that failed", async () => {
		const here = computer({ on: false });
		const { press, button, t } = await open({ channels: true });
		here.unreadable = 1;
		await press(button(t("team.space.turnOn")));
		await settled();
		expect(button(t("team.flows.start.create"))).toBeNull();
		await settled(1_200);
		expect(here.unreadable).toBe(0);
		expect(screen.getAllByText("Harbor").length).toBeGreaterThan(0);
	});

	it("leaves nothing to press again once a turn was taken", async () => {
		const here = computer({ on: false });
		const { press, button, t } = await open({ channels: true });
		const reading = gate();
		here.hold.hub_team_space = reading.passed;
		await press(button(t("team.space.turnOn")));
		expect(button(t("team.space.turnOn"))).toBeNull();
		reading.open();
		await settled();
		expect(here.turns).toEqual([true]);
	});

	it("announces why it couldn't be turned on", async () => {
		const here = computer({ on: false });
		const { press, button, t } = await open({ channels: true });
		here.saves = false;
		await press(button(t("team.space.turnOn")));
		await settled();
		const said = screen.getByText(t("team.notice.hostingSwitch"));
		expect(said.closest('[role="status"]')).toBeTruthy();
	});
});

describe("the switch in Settings", () => {
	it("does not ask for trial workspace names at window startup", async () => {
		computer({ on: true, joined: false });
		await open({ settings: false });
		expect(mocks.invoke).toHaveBeenCalledWith("hub_team_space");
		expect(mocks.invoke).not.toHaveBeenCalledWith("hub_team_trial_workspaces");
	});

	it("asks on a computer that hosts, also before its list came or where it can't be read", async () => {
		for (const unlisted of ["slow", "failed"] as const) {
			const here = computer({ on: true, hosts: true });
			if (unlisted === "slow") here.hold.hub_team_forgettable = gate().passed;
			else here.listFails = true;
			const { press, toggle, question, t } = await open({ settings: true });
			await press(toggle());
			expect(here.turns, unlisted).toEqual([]);
			expect(question()?.getAttribute("aria-label")).toBe(t("team.space.offQuestionUnnamed"));
			cleanup();
			vi.resetModules();
		}
	});

	it("asks by name once it is listed, and asks nothing of who hosts nothing", async () => {
		const hosting = computer({ on: true, hosts: true });
		const first = await open({ settings: true });
		await first.press(first.toggle());
		expect(first.question()?.getAttribute("aria-label")).toBe(
			first.t("team.space.offQuestion", { names: first.listOf(["Harbor"]) }),
		);
		expect(hosting.turns).toEqual([]);
		cleanup();
		vi.resetModules();

		const member = computer({ on: true });
		const second = await open({ settings: true });
		await second.press(second.toggle());
		expect(member.turns).toEqual([false]);
	});

	it("cancels the question on Escape, and leaves Settings open", async () => {
		const here = computer({ on: true, hosts: true });
		const { press, toggle, question, closed } = await open({ settings: true });
		await press(toggle());
		expect(question()).toBeTruthy();
		await act(async () => void fireEvent.keyDown(document.activeElement as Element, { key: "Escape" }));
		expect(question()).toBeNull();
		expect(closed).not.toHaveBeenCalled();
		expect(document.activeElement).toBe(toggle());
		expect(here.turns).toEqual([]);
	});

	it("gives the switch the focus back once it is turned off, and takes it from nothing else", async () => {
		for (const elsewhere of [false, true]) {
			const here = computer({ on: true, hosts: true });
			const answer = gate();
			const { press, toggle, question, t } = await open({ settings: true });
			await press(toggle());
			here.hold.hub_team_link = answer.passed;
			await press(within(question() as HTMLElement).getByRole("button", { name: t("team.space.turnOff") }));
			const field = screen.getByRole("dialog").appendChild(document.createElement("input"));
			answer.open();
			// The person went on elsewhere before it was done.
			if (elsewhere) field.focus();
			await settled();
			expect(question()).toBeNull();
			expect(here.turns).toEqual([false]);
			expect(document.activeElement).toBe(elsewhere ? field : toggle());
			field.remove();
			cleanup();
			vi.resetModules();
		}
	});

	it("forgets a question that another window settled", async () => {
		const here = computer({ on: true, hosts: true });
		const { press, toggle, question } = await open({ settings: true });
		await press(toggle());
		await act(async () => here.turnedElsewhere(false));
		await settled();
		expect(question()).toBeNull();
		await act(async () => here.turnedElsewhere(true));
		await settled();
		expect(question()).toBeNull();
	});

	it("keeps every workspace in its place as it turns, and only says that they are paused", async () => {
		const here = computer({ on: true, hosts: true });
		const { press, button, toggle, t } = await open({ settings: true });
		const harbor = () => screen.queryByRole("region", { name: "Harbor" });
		expect(harbor()).toBeTruthy();
		// Nothing this device or its hub lists comes back for a while.
		const lists = gate();
		for (const command of ["plugin:team|workspaces", "hub_team_list"]) here.hold[command] = lists.passed;
		await press(toggle());
		await press(button(t("team.space.turnOff")));
		await settled();
		expect(toggle().getAttribute("aria-checked")).toBe("false");
		expect(harbor()?.textContent).toContain(t("team.space.paused"));
		expect(harbor()?.textContent).toContain(t("team.flows.settings.hostedHere"));
		await press(toggle());
		await settled();
		// Who the person is there isn't known before the people are read.
		expect(harbor()?.textContent).not.toContain(t("team.flows.role.member"));
		expect(harbor()?.textContent).not.toContain(t("team.space.paused"));
		expect(harbor()?.textContent).toContain(t("team.flows.settings.hostedHere"));
		lists.open();
		await settled();
		expect(harbor()).toBeTruthy();
	});

	it("shows what was just turned, not what stood before", async () => {
		const here = computer({ on: true });
		const { press, toggle } = await open({ settings: true });
		const reading = gate();
		here.hold.hub_team_space = reading.passed;
		await press(toggle());
		expect(here.turns).toEqual([false]);
		expect(toggle().getAttribute("aria-checked")).toBe("false");
		reading.open();
	});

	it("goes by how the switch stands where a turn's answer was lost", async () => {
		const here = computer({ on: true });
		const { press, toggle } = await open({ settings: true });
		here.answerLost = true;
		await press(toggle());
		await settled();
		expect(toggle().getAttribute("aria-checked")).toBe("false");
		expect(screen.queryByRole("status")).toBeNull();
	});

	it("says that an off which wasn't saved may not last, and saves that same off again", async () => {
		const here = computer({ on: true });
		const { press, toggle, button, t } = await open({ settings: true });
		here.saves = false;
		await press(toggle());
		await settled();
		expect(toggle().getAttribute("aria-checked")).toBe("false");
		const said = screen.getByRole("status");
		expect(within(said).getByText(t("team.notice.hostingSwitchOff"))).toBeTruthy();
		// As from the keyboard: the button goes as it is pressed. Back again, it
		// has the focus, not the switch, which Enter would turn on.
		act(() => button(t("common.retry"))?.focus());
		await press(document.activeElement);
		await settled();
		expect(document.activeElement).toBe(button(t("common.retry")));
		// Also where it is refused for another reason.
		here.unreachable = true;
		await press(document.activeElement);
		await settled();
		expect(document.activeElement).toBe(button(t("common.retry")));
		here.unreachable = false;
		here.saves = true;
		await press(document.activeElement);
		await settled();
		expect(here.turns).toEqual([false, false, false, false]);
		expect(button(t("common.retry"))).toBeNull();
		expect(screen.queryByText(t("team.notice.hostingSwitchOff"))).toBeNull();
		expect(document.activeElement).toBe(toggle());
	});

	it("lets go of a refusal once the switch stands otherwise", async () => {
		const here = computer({ on: true });
		const { press, toggle, button, t } = await open({ settings: true });
		const elsewhere = async (on: boolean) => {
			await act(async () => here.turnedElsewhere(on));
			await settled();
		};
		// Refused, and still on: another window turns it off, and that is done.
		here.unreachable = true;
		await press(toggle());
		await settled();
		expect(screen.getByRole("status")).toBeTruthy();
		for (const on of [false, true, false]) {
			await elsewhere(on);
			expect(screen.queryByRole("status"), `on: ${on}`).toBeNull();
			expect(button(t("common.retry")), `on: ${on}`).toBeNull();
		}
		// Off and not saved here, and later turned on and off, which was.
		await elsewhere(true);
		here.unreachable = false;
		here.saves = false;
		await press(toggle());
		await settled();
		expect(button(t("common.retry"))).toBeTruthy();
		await elsewhere(true);
		await elsewhere(false);
		expect(button(t("common.retry"))).toBeNull();
		expect(screen.queryByText(t("team.notice.hostingSwitchOff"))).toBeNull();
	});
});
