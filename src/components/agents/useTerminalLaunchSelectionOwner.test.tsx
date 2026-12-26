// @vitest-environment jsdom

import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { NativeAgentLaunchControls } from "@/components/agents/NativeAgentLaunchControls";
import { useTerminalLaunchSelectionOwner } from "@/components/agents/useTerminalLaunchSelectionOwner";
import { t } from "@/lib/i18n";
import { beginManagedCredentialSwitchTransition } from "@/lib/sessions/managed/managedCredentialSwitchTransition";
import { managedAgentFixture } from "@/test/agentFixtures";
import { agentLaunchSelectionFixture as launchView } from "@/test/agentLaunchSelectionFixture";
import type { Agent } from "@/types";

vi.mock("@/lib/agents/providerModelCatalogSource", () => ({
	agentProviderCatalogSource: () => undefined,
}));

/** The pills as the pane's toolbar and Work's box draw them. */
function Pills({ agent }: { agent: Agent }) {
	const surface = useTerminalLaunchSelectionOwner(agent, {
		launch: launchView({ loaded: true, model: "opus", effort: "high" }),
		project: undefined,
		accounts: [],
		busy: false,
	});
	return surface ? (
		<NativeAgentLaunchControls agent={agent} surface={surface} />
	) : null;
}

const locked = () =>
	screen
		.getByRole("combobox", { name: t("agents.chat.effortLabel") })
		.hasAttribute("disabled");

describe("a terminal agent's launch pills", () => {
	afterEach(cleanup);

	// "Apply now" of a waiting change replaces the runtime: a pick made
	// meanwhile would be built on the selection that is going away (#3902).
	it("take no pick while a waiting change is applied", () => {
		const agent = managedAgentFixture({ provider: "claude" });
		render(<Pills agent={agent} />);
		expect(locked()).toBe(false);

		let end = () => {};
		act(() => {
			end = beginManagedCredentialSwitchTransition(agent.id);
		});
		expect(locked()).toBe(true);

		act(() => end());
		expect(locked()).toBe(false);
	});

	it("take none either while the app's own account switch waits", () => {
		render(
			<Pills
				agent={managedAgentFixture({
					provider: "claude",
					pendingCredentialSwitch: {
						requestId: "request-1",
						targetCredentialId: "work",
					} as Agent["pendingCredentialSwitch"],
				})}
			/>,
		);
		expect(locked()).toBe(true);
	});
});
