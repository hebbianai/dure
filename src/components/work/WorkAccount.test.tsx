// @vitest-environment jsdom
import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { WorkAccount } from "@/components/work/WorkAccount";
import { t } from "@/lib/i18n";
import { momentLabel } from "@/lib/ui/moment";
import { parseLoginUsage } from "@/lib/usage/registeredLoginUsage";
import { managedAgentFixture } from "@/test/agentFixtures";
import { servedLogin } from "@/test/loginUsageFixture";

const { switcher, launch } = vi.hoisted(() => ({ switcher: vi.fn(), launch: vi.fn() }));
vi.mock("@/components/agents/useAgentAccountSwitch", () => ({ useAgentAccountSwitch: switcher }));
vi.mock("@/components/work/useWorkLaunchSelection", () => ({ useWorkLaunchSelection: launch }));
afterEach(cleanup);

it("marks the agent's model in the start notice menu after a failed switch", async () => {
	const agent = managedAgentFixture({ provider: "claude" });
	const now = Math.floor(Date.now() / 1000);
	const resetsAt = now + 86_400;
	const usage = parseLoginUsage(servedLogin("work", {
		capturedAt: now,
		weekly: { usedPercent: 14, resetsAt },
		modelWeekly: [{ model: "Opus", usedPercent: 100, resetsAt }],
	}).usage);
	const suggestion = { from: null, id: "work", name: "Work" };
	launch.mockReturnValue({ launch: { loaded: true, model: "claude-opus-4-1" } });
	switcher.mockReturnValue({
		switcher: {
			provider: agent.provider, hostName: "remote", failure: "provider unavailable",
			open: true, onOpenChange: vi.fn(), accounts: [{ ...suggestion, reading: { signedIn: true, usage } }],
		},
	});
	render(<WorkAccount agent={agent} suggestion={suggestion} />);
	const row = await screen.findByRole("menuitem", { name: /Work/ });
	expect(within(row).getByText("100%")).toBeTruthy();
	expect(row.textContent).toContain(t("usage.limit.fullUntil", { time: momentLabel(resetsAt * 1000, Date.now()) }));
});
