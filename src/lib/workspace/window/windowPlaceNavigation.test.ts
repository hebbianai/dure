// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";
import {
	installWindowPlaceHistory,
	navigateWindowHistory,
	useWindowHistory,
} from "./windowPlaceNavigation";

vi.mock("@/lib/team/direct/appDirectConversations", () => ({
	directConversations: () => ({
		getState: () => ({ rows: [] }),
		subscribe: () => () => {},
	}),
}));
const before = useStore.getState();
const sidebar = useWindowSidebarStore.getState();
const work = useWorkConversationStore.getState();
const fresh = useWorkNewStore.getState();
let stop = () => {};
const settle = () => new Promise<void>((resolve) => queueMicrotask(resolve));
const a = agentFixture({ id: "a" });
const b = agentFixture({ id: "b" });

beforeEach(() => {
	useStore.setState({
		agents: [a, b],
		spaces: [{ id: "desk", name: "Desk" }],
		activeSpaceId: "desk",
		layouts: {},
	});
	useWindowSidebarStore.setState({ tab: "work" });
	useWorkConversationStore.setState({ selected: "local\na", opening: null });
	useWorkNewStore.setState({ open: false });
	stop = installWindowPlaceHistory();
});
afterEach(() => {
	stop();
	useStore.setState(before);
	useWindowSidebarStore.setState(sidebar);
	useWorkConversationStore.setState(work);
	useWorkNewStore.setState(fresh);
});

it("ignores reordering and hidden Work selection while New is shown", async () => {
	useWorkNewStore.setState({ open: true });
	await settle();
	useWorkConversationStore.getState().select("local\nb");
	useStore.setState({ agents: [b, a] });
	await settle();
	expect(navigateWindowHistory("back")).toBe(true);
	expect(useWorkConversationStore.getState().selected).toBe("local\na");
	expect(useWorkNewStore.getState().open).toBe(false);
	expect(useWindowHistory.getState()).toEqual({ back: false, forward: true });
});

it("skips an agent removed after the visit, without turning another selection into a launch", async () => {
	useWorkConversationStore.getState().select("local\nb");
	await settle();
	useWorkNewStore.setState({ open: true });
	await settle();
	useStore.setState({ agents: [a] });
	await settle();
	expect(navigateWindowHistory("back")).toBe(true);
	expect(useWorkConversationStore.getState().selected).toBe("local\na");
	expect(navigateWindowHistory("forward")).toBe(true);
	expect(useWorkNewStore.getState().open).toBe(true);
});

it("coalesces a row click that closes New and selects a conversation into one visit", async () => {
	useWorkNewStore.setState({ open: true });
	await settle();
	useWorkNewStore.getState().close();
	useWorkConversationStore.getState().select("local\nb");
	await settle();
	navigateWindowHistory("back");
	expect(useWorkNewStore.getState().open).toBe(true);
	navigateWindowHistory("back");
	expect(useWorkConversationStore.getState().selected).toBe("local\na");
	expect(useWindowHistory.getState().back).toBe(false);
});

it("keeps a cold Space in history but disables it once the Space is removed", async () => {
	useWindowSidebarStore.getState().setTab("spaces");
	await settle();
	useWindowSidebarStore.getState().setTab("work");
	await settle();
	expect(navigateWindowHistory("back")).toBe(true);
	expect(useWindowSidebarStore.getState().tab).toBe("spaces");
	expect(navigateWindowHistory("forward")).toBe(true);
	useStore.setState({ spaces: [] });
	await settle();
	expect(useWindowHistory.getState().back).toBe(false);
	expect(navigateWindowHistory("back")).toBe(false);
});
