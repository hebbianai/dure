// @vitest-environment jsdom
import { onQuickDispatchRequest } from "@/lib/agents/quickDispatch/quickDispatchActivation";
import { createDockview } from "dockview-react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { maybeAutoOpenOnboarding, openOnboardingPanel } from "./onboardingEntry";
import { useStore } from "@/store";
import {
	registerDockview,
	unregisterDockview,
} from "@/lib/workspace/dock/dockRegistry";

const dispose: Array<() => void> = [];
const initialState = useStore.getState();
beforeEach(() => {
	useStore.setState({
		projects: [],
		uiPrefs: { ...initialState.uiPrefs, onboardingDismissed: false },
	});
});
afterEach(() => {
	for (const cleanup of dispose.splice(0).reverse()) cleanup();
	useStore.setState(initialState, true);
});

function desktop(id = "guide-space") {
	const element = document.createElement("div");
	document.body.append(element);
	const api = createDockview(element, {
		createComponent: () => ({
			element: document.createElement("div"),
			init() {},
		}),
	});
	api.layout(1200, 800);
	registerDockview(id, api);
	dispose.push(() => {
		unregisterDockview(id, api);
		api.dispose();
		element.remove();
	});
	return api;
}

describe("first-run entry through New", () => {
    it.each(["onboarding:main", "pane-restored-guide", "agent:historical-slot"])(
        "opens the one composer without changing a restored pane %s", (id) => {
            const api = desktop();
            api.addPanel({ id, component: "onboarding" });
            const terminal = api.addPanel({ id: "terminal", component: "terminal", params: { draft: "keep", sessionId: "exact-session" } });
            const layout = api.toJSON();
            const requested = vi.fn();
            dispose.push(onQuickDispatchRequest(requested));
            openOnboardingPanel("guide-space");
            expect(requested).toHaveBeenCalledOnce();
            expect(api.toJSON()).toEqual(layout);
            expect(api.activePanel).toBe(terminal);
        },
    );
    it("opens New for a first start with no projects and creates no Space pane", () => {
        const api = desktop();
        const requested = vi.fn();
        dispose.push(onQuickDispatchRequest(requested));
        maybeAutoOpenOnboarding("guide-space");
        expect(requested).toHaveBeenCalledOnce();
        expect(api.panels).toHaveLength(0);
    });
    it("does not reopen first-run entry after dismissal", () => {
        const requested = vi.fn();
        dispose.push(onQuickDispatchRequest(requested));
        useStore.setState((state) => ({ uiPrefs: { ...state.uiPrefs, onboardingDismissed: true } }));
        maybeAutoOpenOnboarding("guide-space");
        expect(requested).not.toHaveBeenCalled();
    });
});
