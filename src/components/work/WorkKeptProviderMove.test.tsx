// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { WorkKeptProviderMove } from "@/components/work/WorkKeptProviderMove";
import { FOLDER_WAITING } from "@/lib/agents/startStepWords";
import { t } from "@/lib/i18n";
import { agentFixture } from "@/test/agentFixtures";

const remove = vi.hoisted(() => vi.fn(async () => true));
vi.mock("@/lib/agents/agentRuntimeAtRestActions", () => ({ removeFromWaitingChange: remove }));

const agentWith = (cause?: string) =>
	agentFixture({
		id: "chatty",
		provider: "claude",
		atRest: {
			changeId: "change-1",
			askedRevision: 1,
			choice: { moveTo: { providerId: "codex", account: { id: "codex-work" } } },
			askedAtMs: 1,
			deadlineMs: 2,
			...(cause !== undefined && { cause }),
		},
	});
const stay = t("agents.move.stay", { from: "Claude Code" });

afterEach(() => {
	cleanup();
	vi.clearAllMocks();
});

it("says that the agent moves when its turn ends, and takes that back with one press", async () => {
	render(<WorkKeptProviderMove agent={agentWith()} />);
	expect(screen.getByRole("status").textContent).toBe(t("agents.move.waits", { provider: "Codex" }));
	fireEvent.click(screen.getByRole("button", { name: stay }));
	await waitFor(() =>
		expect(remove).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ agentId: "chatty" }), "moveTo"),
	);
});

it.each([
	["agent_runtime_wake_at_limit", t("agents.move.atLimit", { to: "Codex" })],
	[FOLDER_WAITING, t("agents.move.folderUntrusted", { to: "Codex" })],
	["deadline_passed", t("agents.move.waitRanOut")],
	["agent_runtime_transition_request_invalid", t("agents.move.tryAgain", { to: "Codex" })],
])("says why a move that ended was not made: %s", (cause, reason) => {
	render(<WorkKeptProviderMove agent={agentWith(cause)} />);
	expect(screen.getByText(t("agents.move.ended", { provider: "Codex", reason }))).toBeTruthy();
	expect(screen.getByRole("button", { name: stay })).toBeTruthy();
	expect(screen.queryByRole("status")).toBeNull();
});

it("shows nothing for an agent that keeps no move", () => {
	const { container } = render(<WorkKeptProviderMove agent={agentFixture({ id: "chatty", provider: "claude" })} />);
	expect(container.firstChild).toBeNull();
});
