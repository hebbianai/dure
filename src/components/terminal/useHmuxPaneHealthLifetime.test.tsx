// @vitest-environment jsdom
import { renderHook } from "@testing-library/react";
import { StrictMode } from "react";
import { afterEach, expect, it } from "vitest";
import { useHmuxPaneHealthLifetime } from "@/components/terminal/useHmuxPaneHealthLifetime";
import {
	beginHmuxPaneRecovery,
	clearHmuxPaneHealth,
	getHmuxPaneHealth,
} from "@/lib/terminal/hmuxPaneHealthStore";
import { managedBindingFixture } from "@/test/agentFixtures";

const PANE = "space:agent:one";
const lost = managedBindingFixture({ sessionId: "lost" });

afterEach(() => clearHmuxPaneHealth(PANE));

it("ends the wait for a restored session only when the view turns to another one", () => {
	const view = renderHook(
		(props: { binding: typeof lost; elsewhere: boolean }) =>
			useHmuxPaneHealthLifetime(PANE, props.binding, props.elsewhere),
		{
			initialProps: { binding: lost, elsewhere: false },
			wrapper: StrictMode,
		},
	);
	beginHmuxPaneRecovery(PANE, "reboot").restoredElsewhere(60_000);
	// A large window takes the presentation over, and gives it back.
	view.rerender({ binding: lost, elsewhere: true });
	view.rerender({ binding: lost, elsewhere: false });
	expect(getHmuxPaneHealth(PANE)?.state).toBe("recovering");

	view.rerender({
		binding: managedBindingFixture({ sessionId: "successor" }),
		elsewhere: false,
	});
	expect(getHmuxPaneHealth(PANE)).toBeUndefined();
	view.unmount();
});
