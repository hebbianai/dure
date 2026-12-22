import type { DockviewApi } from "dockview-react";
import {
	afterEach,
	beforeAll,
	beforeEach,
	describe,
	expect,
	it,
	vi,
} from "vitest";

/** The window's return listener, as the large window's close reaches it. */
const handoff = vi.hoisted(() => ({
	prepare: undefined as
		| undefined
		| ((request: {
				workspaceId: string;
				sessionId: string;
				sourcePaneOwnerId?: string;
				generation: string;
				expiresAtMs: number;
		  }) => unknown),
}));

vi.mock("./largeViewReturnHandoff", () => ({
	subscribeLargeViewReturnLifecycleRequests: (handlers: {
		prepare: typeof handoff.prepare;
	}) => {
		handoff.prepare = handlers.prepare;
		return () => {};
	},
}));

import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { onDesktopPrewarmRequest } from "@/lib/workspace/desktop/desktopPrewarm";
import {
	registerDockview,
	unregisterDockview,
} from "@/lib/workspace/dock/dockRegistry";
import { useStore } from "@/store";
import { bindLargeViewReturnSource } from "./largeViewReturnSourceRuntime";

const HERE = "space-here";
const THERE = "space-there";
const PANE = "agent:agent-a";
const SOURCE = `${THERE}:${PANE}`;

/** A Dockview that records whether the source pane was brought forward. */
function fakeDockview(panelIds: readonly string[]) {
	const setActive = vi.fn();
	const focus = vi.fn();
	const ownerDocument = {
		activeElement: null,
		addEventListener: vi.fn(),
	} as unknown as Document;
	const group = {
		api: { isVisible: true, setVisible: vi.fn() },
		element: { contains: () => false } as unknown as HTMLElement,
		panels: [] as unknown[],
	};
	const panel = {
		api: {
			setActive,
			getWindow: () => ({ document: ownerDocument }) as Window,
			group,
		},
		group,
	};
	group.panels = [panel];
	const api = {
		focus,
		getPanel: (id: string) => (panelIds.includes(id) ? panel : undefined),
	} as unknown as DockviewApi;
	return { api, setActive, focus };
}

const registered: { desktopId: string; api: DockviewApi }[] = [];
function mount(desktopId: string, panelIds: readonly string[]) {
	const dockview = fakeDockview(panelIds);
	registerDockview(desktopId, dockview.api);
	registered.push({ desktopId, api: dockview.api });
	return dockview;
}

/** The source pane's terminal, registered for the return. */
function sourceTerminal() {
	const conceal = vi.fn();
	const source = bindLargeViewReturnSource({
		workspaceId: "workspace-a",
		sessionId: "session-a",
		sourcePaneOwnerId: SOURCE,
		legacyEligible: () => false,
		conceal,
		reveal: vi.fn(),
	});
	return { conceal, dispose: () => source.dispose() };
}

let generation = 0;
/** What the large window's close sends to the window that owns the pane. */
function returnRequest() {
	generation += 1;
	return handoff.prepare?.({
		workspaceId: "workspace-a",
		sessionId: "session-a",
		sourcePaneOwnerId: SOURCE,
		generation: `return-${generation}`,
		expiresAtMs: Date.now() + 1_000,
	});
}

/** Where the window is: what it shows, the active Space and Work's pick. */
function windowPlace() {
	return {
		tab: useWindowSidebarStore.getState().tab,
		activeSpaceId: useStore.getState().activeSpaceId,
		selected: useWorkConversationStore.getState().selected,
	};
}

const terminals: { dispose(): void }[] = [];

beforeAll(() => {
	// The window's first terminal installs its return listener.
	sourceTerminal().dispose();
	expect(handoff.prepare).toBeTypeOf("function");
});

beforeEach(() => {
	useStore.setState({
		spaces: [
			{ id: HERE, name: "Here" },
			{ id: THERE, name: "There" },
		],
		layouts: { [THERE]: { panels: { [PANE]: { params: {} } } } },
		activeSpaceId: HERE,
	});
	useWindowSidebarStore.getState().setTab("spaces");
	useWorkConversationStore.getState().select("local\nagent-a");
});

afterEach(() => {
	for (const terminal of terminals.splice(0)) terminal.dispose();
	for (const entry of registered.splice(0)) {
		unregisterDockview(entry.desktopId, entry.api);
	}
});

describe("closing an agent's large window", () => {
	it("keeps the Work view in front while the pane takes its view back", async () => {
		const dockview = mount(THERE, [PANE]);
		useWindowSidebarStore.getState().setTab("work");
		const before = windowPlace();
		const terminal = sourceTerminal();
		terminals.push(terminal);

		const prepared = await returnRequest();

		expect(prepared).toBeTypeOf("function");
		expect(terminal.conceal).toHaveBeenCalledOnce();
		expect(windowPlace()).toEqual(before);
		expect(before).toMatchObject({ tab: "work", activeSpaceId: HERE });
		expect(dockview.setActive).not.toHaveBeenCalled();
		expect(dockview.focus).not.toHaveBeenCalled();
	});

	it("stays on the Space shown when the pane lives in another", async () => {
		const dockview = mount(THERE, [PANE]);
		mount(HERE, []);
		const before = windowPlace();
		terminals.push(sourceTerminal());

		expect(await returnRequest()).toBeTypeOf("function");

		expect(windowPlace()).toEqual(before);
		expect(before).toMatchObject({ tab: "spaces", activeSpaceId: HERE });
		expect(dockview.setActive).not.toHaveBeenCalled();
		expect(dockview.focus).not.toHaveBeenCalled();
	});

	it("gives the pane keyboard focus back when its Space is the one shown", async () => {
		const dockview = mount(THERE, [PANE]);
		useStore.setState({ activeSpaceId: THERE });
		terminals.push(sourceTerminal());

		expect(await returnRequest()).toBeTypeOf("function");

		expect(windowPlace()).toMatchObject({
			tab: "spaces",
			activeSpaceId: THERE,
		});
		expect(dockview.setActive).toHaveBeenCalledOnce();
		expect(dockview.focus).toHaveBeenCalledOnce();
	});

	it("mounts a cold Space in the background and waits for the pane's terminal", async () => {
		useWindowSidebarStore.getState().setTab("work");
		const before = windowPlace();
		const prewarmed: string[] = [];
		const stop = onDesktopPrewarmRequest((desktopId) => {
			prewarmed.push(desktopId);
		});
		try {
			const pending = returnRequest();
			expect(prewarmed).toEqual([THERE]);
			// The Space mounts and the pane's terminal registers.
			mount(THERE, [PANE]);
			const terminal = sourceTerminal();
			terminals.push(terminal);

			expect(await pending).toBeTypeOf("function");
			expect(terminal.conceal).toHaveBeenCalledOnce();
			expect(windowPlace()).toEqual(before);
		} finally {
			stop();
		}
	});

	it("refuses a pane that its Space no longer holds", async () => {
		mount(THERE, []);
		useStore.setState({ layouts: {} });
		useWindowSidebarStore.getState().setTab("work");
		const terminal = sourceTerminal();
		terminals.push(terminal);

		expect(await returnRequest()).toBe(false);
		expect(terminal.conceal).not.toHaveBeenCalled();
		expect(windowPlace().tab).toBe("work");
	});
});
