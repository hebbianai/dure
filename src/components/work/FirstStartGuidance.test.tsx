// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { useRef } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FirstStartFacts } from "@/lib/onboarding/firstStartHints";
import type { DirectConversation } from "@/lib/team/direct/directConversations";

const state = vi.hoisted(() => ({
	hydrated: true,
	facts: {
		read: true,
		hasAgents: false,
		started: false,
		rows: [],
	} as FirstStartFacts,
	selected: undefined as { direct: { key: string } } | undefined,
	every: [] as { key: string; direct: { key: string } }[],
	newRequested: vi.fn(),
	openConversation: vi.fn(async () => {}),
	settings: vi.fn(),
}));
vi.mock("@/components/agents/useAgentIndex", () => ({
	useAgentRegistryHydrated: () => state.hydrated,
}));
vi.mock("@/components/work/useFirstStartFacts", () => ({
	useFirstStartFacts: () => state.facts,
}));
vi.mock("@/components/work/useWorkConversations", () => ({
	useWorkConversations: () => ({
		selected: state.selected,
		every: state.every,
		waiting: false,
		direct: {},
	}),
}));
vi.mock("@/lib/team/direct/appDirectConversations", () => ({
	directConversations: () => ({
		workspaceOf: () => ({ organization: "exact-org" }),
	}),
}));
vi.mock("@/lib/agents/quickDispatch/quickDispatchActivation", () => ({
	requestQuickDispatch: state.newRequested,
}));
vi.mock("@/lib/work/openWorkConversation", () => ({
	openWorkConversation: state.openConversation,
}));
vi.mock("@/lib/settings/settingsBus", () => ({
	openSettingsPage: state.settings,
}));

import { FirstStartGuidance } from "./FirstStartGuidance";
import { t } from "@/lib/i18n";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useStore } from "@/store";

const initial = useStore.getState();
let width = 248;
let height = 776;
let measure: (() => void) | undefined;
function Fixture({ blocked = false }: { blocked?: boolean }) {
	const container = useRef<HTMLDivElement>(null);
	return (
		<div
			ref={(element) => {
				container.current = element;
				if (element)
					Object.defineProperties(element, {
						clientWidth: { configurable: true, get: () => width },
						clientHeight: { configurable: true, get: () => height },
					});
			}}
		>
			<FirstStartGuidance container={container} blocked={blocked} />
		</div>
	);
}
const row: DirectConversation = {
	key: "backend\nconversation",
	source: { profile: "backend" },
	conversation: "exact-conversation",
	kind: "dm",
	with: [
		{ principal: "person", kind: "person" },
		{ principal: "agent", kind: "agent", agentId: "agent-id" },
	],
	newest: {
		seq: 2,
		atMs: 1,
		author: "agent",
		text: "Should I fix the slow fixture first?",
		files: 0,
	},
	unread: 1,
	lastReadSeq: 1,
	notSent: false,
};

beforeEach(() => {
	state.hydrated = true;
	state.facts = { read: true, hasAgents: false, started: false, rows: [] };
	state.selected = undefined;
	state.every = [];
	useWorkConversationStore.setState({
		columns: [],
		selected: null,
		compose: null,
	});
	state.newRequested.mockClear();
	state.openConversation.mockClear();
	state.settings.mockClear();
	width = 248;
	height = 776;
	vi.spyOn(document, "hasFocus").mockReturnValue(true);
	vi.stubGlobal(
		"ResizeObserver",
		class {
			constructor(callback: () => void) {
				measure = callback;
			}
			observe() {}
			disconnect() {}
		},
	);
	useStore.setState({
		agents: [],
		language: "en",
		uiPrefs: {
			...initial.uiPrefs,
			onboardingDismissed: false,
			firstStartHintsSeen: [],
		},
		stats: { ...initial.stats, agentsStarted: 0 },
	});
	useWindowSidebarStore.getState().setTab("spaces");
	useWorkNewStore.setState({ open: false, started: null });
});
afterEach(() => {
	cleanup();
	useStore.setState(initial, true);
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
});

describe("one nonblocking first-start card", () => {
	it("does not initialize history before preferences have hydrated", async () => {
		state.hydrated = false;
		useStore.setState({
			uiPrefs: {
				...initial.uiPrefs,
				onboardingDismissed: false,
				firstStartHintsSeen: undefined,
			},
		});
		const mounted = render(<Fixture />);
		expect(useStore.getState().uiPrefs.firstStartHintsSeen).toBeUndefined();
		state.hydrated = true;
		mounted.rerender(<Fixture />);
		expect(
			await screen.findByRole("button", {
				name: t("onboarding.firstSteps.new.action"),
			}),
		).toBeTruthy();
	});

	it("offers New from another view, retires on action, and never returns after remount", async () => {
		const mounted = render(<Fixture />);
		fireEvent.click(
			await screen.findByRole("button", {
				name: t("onboarding.firstSteps.new.action"),
			}),
		);
		expect(state.newRequested).toHaveBeenCalledOnce();
		expect(useStore.getState().uiPrefs.firstStartHintsSeen).toContain("new");
		mounted.unmount();
		render(<Fixture />);
		expect(
			screen.queryByRole("button", {
				name: t("onboarding.firstSteps.new.action"),
			}),
		).toBeNull();
	});
	it.each([true, false])(
		"does not consume New exposure while its explicit/empty view is open (%s)",
		(explicit) => {
			useWindowSidebarStore.getState().setTab("work");
			useWorkNewStore.setState({ open: explicit });
			render(<Fixture />);
			expect(
				screen.queryByRole("button", {
					name: t("onboarding.firstSteps.new.action"),
				}),
			).toBeNull();
			expect(useStore.getState().uiPrefs.firstStartHintsSeen).toEqual([]);
		},
	);
	it("defers at the minimum sidebar width without consuming the invitation", async () => {
		width = 155;
		render(<Fixture />);
		expect(useStore.getState().uiPrefs.firstStartHintsSeen).toEqual([]);
		await act(async () => {
			width = 248;
			measure?.();
		});
		expect(
			await screen.findByRole("button", {
				name: t("onboarding.firstSteps.new.action"),
			}),
		).toBeTruthy();
	});
	it("offers nothing behind Settings or when the window has no focus", () => {
		const mounted = render(<Fixture blocked />);
		expect(useStore.getState().uiPrefs.firstStartHintsSeen).toEqual([]);
		mounted.unmount();
		vi.mocked(document.hasFocus).mockReturnValue(false);
		render(<Fixture />);
		expect(useStore.getState().uiPrefs.firstStartHintsSeen).toEqual([]);
	});
	it("does not retire a hint on render, surviving focus loss, Settings, resize, and remount until dismissed or acted on", async () => {
		const mounted = render(<Fixture />);
		expect(
			await screen.findByRole("button", {
				name: t("onboarding.firstSteps.new.action"),
			}),
		).toBeTruthy();
		expect(useStore.getState().uiPrefs.firstStartHintsSeen).toEqual([]);

		// Transient focus loss does not retire the hint.
		vi.mocked(document.hasFocus).mockReturnValue(false);
		fireEvent(window, new Event("blur"));
		expect(useStore.getState().uiPrefs.firstStartHintsSeen).toEqual([]);

		// Opening Settings hides the card without retiring it; closing Settings restores it.
		mounted.rerender(<Fixture blocked />);
		expect(
			screen.queryByRole("button", {
				name: t("onboarding.firstSteps.new.action"),
			}),
		).toBeNull();
		expect(useStore.getState().uiPrefs.firstStartHintsSeen).toEqual([]);

		vi.mocked(document.hasFocus).mockReturnValue(true);
		fireEvent(window, new Event("focus"));
		mounted.rerender(<Fixture blocked={false} />);
		expect(
			await screen.findByRole("button", {
				name: t("onboarding.firstSteps.new.action"),
			}),
		).toBeTruthy();

		// Unmounting and remounting before dismissal still shows the unread hint.
		mounted.unmount();
		render(<Fixture />);
		expect(
			await screen.findByRole("button", {
				name: t("onboarding.firstSteps.new.action"),
			}),
		).toBeTruthy();
		expect(useStore.getState().uiPrefs.firstStartHintsSeen).toEqual([]);
	});

	it("keeps the card visible without the animated scene on shorter sidebars, and hides below the compact floor without retiring", async () => {
		height = 520;
		render(<Fixture />);
		expect(
			await screen.findByRole("button", {
				name: t("onboarding.firstSteps.new.action"),
			}),
		).toBeTruthy();
		expect(document.querySelector(".first-start-scene")).toBeNull();
		expect(useStore.getState().uiPrefs.firstStartHintsSeen).toEqual([]);

		// Growing to >= 640px shows the animated scene.
		await act(async () => {
			height = 640;
			measure?.();
		});
		expect(document.querySelector(".first-start-scene")).not.toBeNull();

		// Shrinking below the compact floor hides the card without retiring it.
		await act(async () => {
			height = 400;
			measure?.();
		});
		expect(
			screen.queryByRole("button", {
				name: t("onboarding.firstSteps.new.action"),
			}),
		).toBeNull();
		expect(useStore.getState().uiPrefs.firstStartHintsSeen).toEqual([]);

		// Growing back into the compact range restores the card without the scene.
		await act(async () => {
			height = 440;
			measure?.();
		});
		expect(
			await screen.findByRole("button", {
				name: t("onboarding.firstSteps.new.action"),
			}),
		).toBeTruthy();
		expect(document.querySelector(".first-start-scene")).toBeNull();
	});

	it("dismisses with Not now or Escape, retiring the hint without advancing to a different unfinished action", async () => {
		const mounted = render(<Fixture />);
		await screen.findByRole("button", {
			name: t("onboarding.firstSteps.new.action"),
		});
		fireEvent.keyDown(window, { key: "Escape" });
		await waitFor(() =>
			expect(
				screen.queryByRole("button", {
					name: t("onboarding.firstSteps.new.action"),
				}),
			).toBeNull(),
		);
		expect(useStore.getState().uiPrefs.firstStartHintsSeen).toEqual(["new"]);
		mounted.unmount();
		// Remounting after Escape does not bring the dismissed card back.
		const afterEscape = render(<Fixture />);
		expect(
			screen.queryByRole("button", {
				name: t("onboarding.firstSteps.new.action"),
			}),
		).toBeNull();
		afterEscape.unmount();

		act(() =>
			useStore.setState({
				uiPrefs: {
					...initial.uiPrefs,
					onboardingDismissed: false,
					firstStartHintsSeen: [],
				},
			}),
		);
		const second = render(<Fixture />);
		fireEvent.click(
			await screen.findByRole("button", {
				name: t("onboarding.firstSteps.notNow"),
			}),
		);
		expect(useStore.getState().uiPrefs.firstStartHintsSeen).toEqual(["new"]);
		expect(
			screen.queryByRole("button", {
				name: t("onboarding.firstSteps.phone.action", { page: t("settings.nav.phone") }),
			}),
		).toBeNull();
		second.unmount();
		render(<Fixture />);
		expect(
			screen.queryByRole("button", {
				name: t("onboarding.firstSteps.new.action"),
			}),
		).toBeNull();
	});
	it("leaves the card when Escape belongs to the Work composer, but dismisses from a card button", async () => {
		state.facts = {
			read: true,
			started: true,
			hasAgents: true,
			rows: [{ row, facts: { answered: true, replied: false } }],
		};
		state.selected = { direct: { key: "another-conversation" } };
		useWindowSidebarStore.getState().setTab("work");
		render(
			<>
				<Fixture />
				<textarea aria-label="Work reply" />
			</>,
		);
		const action = await screen.findByRole("button", {
			name: t("onboarding.firstSteps.reply.action"),
		});
		const composer = screen.getByRole("textbox", { name: "Work reply" });
		composer.focus();
		fireEvent.keyDown(composer, { key: "Escape" });
		expect(action.isConnected).toBe(true);
		action.focus();
		fireEvent.keyDown(action, { key: "Escape" });
		expect(action.isConnected).toBe(false);
	});
	it("opens the exact unread conversation and requests its composer, never the already open one", async () => {
		state.facts = {
			read: true,
			started: true,
			hasAgents: true,
			rows: [{ row, facts: { answered: true, replied: false } }],
		};
		state.selected = { direct: { key: row.key } };
		useWindowSidebarStore.getState().setTab("work");
		const mounted = render(<Fixture />);
		expect(
			screen.queryByRole("button", {
				name: t("onboarding.firstSteps.reply.action"),
			}),
		).toBeNull();
		expect(useStore.getState().uiPrefs.firstStartHintsSeen).not.toContain(
			"reply",
		);
		state.selected = { direct: { key: "another-backend\nconversation" } };
		mounted.rerender(<Fixture />);
		fireEvent.click(
			await screen.findByRole("button", {
				name: t("onboarding.firstSteps.reply.action"),
			}),
		);
		expect(state.openConversation).toHaveBeenCalledWith(
			{ organization: "exact-org", conversation: "exact-conversation" },
			{ focusComposer: true },
		);
	});
	it("defers Reply without consuming it while its conversation is open beside another", async () => {
		state.facts = {
			read: true,
			started: true,
			hasAgents: true,
			rows: [{ row, facts: { answered: true, replied: false } }],
		};
		state.selected = { direct: { key: "another-conversation" } };
		state.every = [{ key: "backend\nagent-id", direct: { key: row.key } }];
		useWorkConversationStore.setState({
			columns: ["backend\nagent-id", "another-agent"],
		});
		useWindowSidebarStore.getState().setTab("work");
		render(<Fixture />);
		expect(
			screen.queryByRole("button", {
				name: t("onboarding.firstSteps.reply.action"),
			}),
		).toBeNull();
		expect(useStore.getState().uiPrefs.firstStartHintsSeen).not.toContain(
			"reply",
		);
		act(() =>
			useWorkConversationStore.setState({ columns: ["another-agent"] }),
		);
		expect(
			await screen.findByRole("button", {
				name: t("onboarding.firstSteps.reply.action"),
			}),
		).not.toBeNull();
	});
	it("keeps the Phone card unretired while visible, then retires it and opens the settings page on click", async () => {
		state.facts = {
			read: true,
			started: true,
			hasAgents: true,
			phone: false,
			rows: [{ row, facts: { answered: true, replied: true } }],
		};
		render(<Fixture />);
		const action = await screen.findByRole("button", {
			name: t("onboarding.firstSteps.phone.action", { page: t("settings.nav.phone") }),
		});
		expect(useStore.getState().uiPrefs.firstStartHintsSeen).toEqual([
			"new",
			"reply",
		]);
		expect(screen.getByText(t("onboarding.firstSteps.phone.body", { page: t("settings.nav.phone") }))).toBeTruthy();
		fireEvent.click(action);
		expect(state.settings).toHaveBeenCalledWith("mobile");
		expect(useStore.getState().uiPrefs.firstStartHintsSeen).toEqual([
			"new",
			"reply",
			"phone",
		]);
	});
});
