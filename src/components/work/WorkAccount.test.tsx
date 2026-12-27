// @vitest-environment jsdom
import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { WorkAccount } from "@/components/work/WorkAccount";
import { currentLang, ensureLangLoaded, setLang } from "@/lib/i18n";
import { CLOCK, formatMomentIn } from "@/lib/ui/clockMoment";
import { parseLoginUsage } from "@/lib/usage/registeredLoginUsage";
import { managedAgentFixture } from "@/test/agentFixtures";
import { servedLogin } from "@/test/loginUsageFixture";

const { switcher, launch } = vi.hoisted(() => ({ switcher: vi.fn(), launch: vi.fn() }));
vi.mock("@/components/agents/useAgentAccountSwitch", () => ({ useAgentAccountSwitch: switcher }));
vi.mock("@/components/work/useWorkLaunchSelection", () => ({ useWorkLaunchSelection: launch }));
const original = currentLang();
afterEach(() => {
	cleanup();
	vi.useRealTimers();
	setLang(original);
});

it("marks the agent's model in the start notice menu after a failed switch", async () => {
	await ensureLangLoaded("ko");
	setLang("ko");
	vi.useFakeTimers({ toFake: ["Date"] });
	vi.setSystemTime(new Date(2026, 4, 6, 15));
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
	// Node versions name the Korean half of the day differently.
	const full = `한도 소진, 목 ${formatMomentIn("ko", "clock", CLOCK, resetsAt * 1000)}까지`;
	expect(row.textContent).toContain(`주간 · Opus · ${full}`);
	expect(row.querySelector(".text-status-warn")?.textContent).toBe(full);
});
