// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import {
	type PaneParams,
	usePaneChromeState,
} from "@/components/workspace/usePaneChromeState";
import { agentPinKey, isAgentPinned } from "@/lib/agents/agentPin";
import { panePinKey } from "@/lib/workspace/pane/panePin";
import { useStore } from "@/store";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";

const initial = useStore.getState();
afterEach(() => {
	cleanup();
	useStore.setState(initial, true);
});

function seeded() {
	const currentBinding = managedBindingFixture({
		sessionId: "current-runtime",
	});
	const previousBinding = managedBindingFixture({
		sessionId: "previous-runtime",
	});
	useStore.setState({
		agents: [
			agentFixture({
				id: "current",
				sessionId: "current-runtime",
				runtimeBinding: currentBinding,
			}),
			agentFixture({
				id: "previous",
				sessionId: "previous-runtime",
				runtimeBinding: previousBinding,
			}),
		],
	});
	return { currentBinding, previousBinding };
}
const common = {
	desktopId: "one",
	paneRuntimeId: "one:slot",
	includeSwitchCandidates: false,
};

it("keeps the pin of a pane that shows an agent with the agent, and a shell's with the pane", () => {
	seeded();
	const agentPane = renderHook(() =>
		usePaneChromeState({
			...common,
			panelId: "slot",
			component: "agent",
			params: { agentRef: { agentId: "current" } },
		}),
	);
	const shell = renderHook(() =>
		usePaneChromeState({ ...common, panelId: "term:1", component: "terminal", params: {} }),
	);
	expect(agentPane.result.current.pinKey).toBe(agentPinKey("local", "current"));
	expect(shell.result.current.pinKey).toBe(panePinKey("one", "term:1"));

	act(() => agentPane.result.current.togglePanePin(agentPane.result.current.pinKey));
	expect(agentPane.result.current.pinned).toBe(true);
	expect(shell.result.current.pinned).toBe(false);
	expect(isAgentPinned(useStore.getState().pinnedPanes, "local", "current")).toBe(true);
	// The same agent in another pane reads the same pin.
	const second = renderHook(() =>
		usePaneChromeState({
			...common,
			desktopId: "two",
			panelId: "agent:current",
			component: "agent",
			params: { agentRef: { agentId: "current" } },
		}),
	);
	expect(second.result.current.pinned).toBe(true);
});

it("does not read a terminal session from a Diff pane's provenance sessionId", () => {
	seeded();
	const props = {
		...common,
		panelId: "slot",
		component: "diff",
		params: { agentId: "current", sessionId: "terminal-session" },
	};
	const hook = renderHook(() => usePaneChromeState(props));
	expect(hook.result.current.sessionId).toBeUndefined();
});

describe.each(["slot", "agent:previous", "launcher:previous"])(
	"chrome target reference in %s",
	(panelId) => {
		it("shows the explicitly referenced Agent and its runtime", () => {
			const { currentBinding } = seeded();
			const props = {
				...common,
				panelId,
				component: "agent",
				params: { agentRef: { agentId: "current" } },
			};
			const hook = renderHook(() => usePaneChromeState(props));
			expect(hook.result.current.agent?.id).toBe("current");
			expect(hook.result.current.hmuxBinding).toEqual(currentBinding);
			expect(hook.result.current.sessionId).toBe("current-runtime");
		});
		it("uses terminal content even when its initial ID resembled an Agent", () => {
			const { currentBinding } = seeded();
			const props = {
				...common,
				panelId,
				component: "terminal",
				params: { binding: currentBinding, agentRef: { agentId: "previous" } },
			};
			const hook = renderHook(() => usePaneChromeState(props));
			expect(hook.result.current.agent).toBeUndefined();
			expect(hook.result.current.hmuxBinding).toEqual(currentBinding);
		});
		it.each([null, {}, { agentId: "" }])(
			"does not use copied runtime params when an explicit Agent reference is invalid: %j",
			(agentRef) => {
				const { currentBinding } = seeded();
				const props = {
					...common,
					panelId,
					component: "agent",
					params: {
						agentRef,
						binding: currentBinding,
						sessionId: "copied-runtime",
					} as PaneParams,
				};
				const hook = renderHook(() => usePaneChromeState(props));
				expect(hook.result.current.agent).toBeUndefined();
				expect(hook.result.current.hmuxBinding).toBeUndefined();
				expect(hook.result.current.sessionId).toBeUndefined();
			},
		);
	},
);
