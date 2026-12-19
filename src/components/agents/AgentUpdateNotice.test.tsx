// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AgentUpdateDialog } from "@/components/agents/AgentUpdateDialog";
import { AgentUpdateNotice } from "@/components/agents/AgentUpdateNotice";
import { agentUpdateBackend } from "@/lib/agents/agentUpdateBackend";
import { resetAgentUpdateRunForTest } from "@/lib/agents/agentUpdateRun";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { t } from "@/lib/i18n";
import { useStore } from "@/store";
import {
	hmuxSessionSummaryFixture,
	managedAgentFixture,
	managedBindingFixture,
} from "@/test/agentFixtures";

vi.mock("@/lib/ipc/core", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc/core")>()),
	backendCapabilities: () => Promise.resolve({ packageVersion: "0.2.150" }),
}));

vi.mock("@/lib/agents/agentUpdateBackend", () => ({
	agentUpdateBackend: {
		update: vi.fn(),
		startAgain: vi.fn(),
		host: () => ({ revision: "1", resting: { kind: "ready", scheduled: false } }),
		focused: () => new Set<string>(),
		watchHosts: () => () => {},
		now: () => 0,
	},
}));

const initial = useStore.getState();

function seed(names: readonly string[]) {
	const agents = names.map((name, index) =>
		managedAgentFixture({
			id: `agent-${index}`,
			name,
			sessionId: `session-${index}`,
			runtimeBinding: managedBindingFixture({
				sessionId: `session-${index}`,
				workspaceId: "workspace-1",
			}),
		}),
	);
	useStore.setState({
		agents,
		projects: [
			{ id: "project-1", name: "repo", path: "/repo", kind: "local", isRepo: true },
		],
		hmuxSessionMetadata: Object.fromEntries(
			agents.map((agent) => [
				hmuxSessionMetadataKey("workspace-1", agent.sessionId),
				hmuxSessionSummaryFixture({
					sessionId: agent.sessionId,
					workspaceId: "workspace-1",
					health: "compatible_old_healthy",
					hostBuildVersion: "0.2.142+f384a6bb3981",
				}),
			]),
		),
	});
}

function renderCorner() {
	return render(
		<>
			<AgentUpdateNotice />
			<AgentUpdateDialog />
		</>,
	);
}

beforeEach(() => {
	useStore.setState(initial, true);
	resetAgentUpdateRunForTest();
});
afterEach(() => {
	cleanup();
	vi.mocked(agentUpdateBackend.update).mockReset();
	vi.mocked(agentUpdateBackend.startAgain).mockReset();
});

describe("Update agents", () => {
	it("says which agents run an older Dure, and Not now keeps it away for this version", async () => {
		seed(["Builder", "Reviewer"]);
		renderCorner();

		expect(
			await screen.findByRole("heading", {
				name: t("agents.update.cardTitleMany", { count: 2 }),
			}),
		).toBeTruthy();
		expect(
			screen.getByText(t("agents.update.cardBodyMany", { version: "0.2.150" })),
		).toBeTruthy();

		fireEvent.click(screen.getByRole("button", { name: t("agents.update.notNow") }));
		expect(screen.queryByRole("heading")).toBeNull();
		expect(useStore.getState().uiPrefs.agentUpdateNotNow).toBe("0.2.150");
	});

	it("opens the list first, and restarts nothing until the person says so", async () => {
		seed(["Builder", "Reviewer"]);
		vi.mocked(agentUpdateBackend.update).mockResolvedValue({ kind: "updated" });
		renderCorner();

		fireEvent.click(
			await screen.findByRole("button", { name: t("agents.update.open") }),
		);
		expect(
			screen.getByRole("dialog", { name: t("agents.update.title") }),
		).toBeTruthy();
		expect(screen.getByText("Builder")).toBeTruthy();
		expect(screen.getAllByText("0.2.142 → 0.2.150")).toHaveLength(2);
		expect(screen.getAllByText(t("agents.update.state.ready"))).toHaveLength(2);
		expect(agentUpdateBackend.update).not.toHaveBeenCalled();

		fireEvent.click(
			screen.getByRole("button", {
				name: t("agents.update.startMany", { count: 2 }),
			}),
		);
		await waitFor(() =>
			expect(screen.getAllByText(t("agents.update.state.updated"))).toHaveLength(2),
		);
		expect(agentUpdateBackend.update).toHaveBeenCalledTimes(2);
	});

	it("shows an agent that stopped and didn't start as the one danger row, with Start again", async () => {
		seed(["Builder", "Reviewer"]);
		vi.mocked(agentUpdateBackend.update)
			.mockResolvedValueOnce({
				kind: "start_failed",
				message: t("agents.update.startRefused"),
			})
			.mockResolvedValue({ kind: "updated" });
		vi.mocked(agentUpdateBackend.startAgain).mockResolvedValue({
			kind: "updated",
		});
		renderCorner();
		fireEvent.click(
			await screen.findByRole("button", { name: t("agents.update.open") }),
		);
		fireEvent.click(
			screen.getByRole("button", {
				name: t("agents.update.startMany", { count: 2 }),
			}),
		);

		const failed = await screen.findByText(
			t("agents.update.state.startFailed", {
				version: "0.2.150",
				message: t("agents.update.startRefused"),
			}),
		);
		expect(failed.className).toContain("text-destructive");
		// The run stopped there: the other agent was not taken.
		expect(agentUpdateBackend.update).toHaveBeenCalledTimes(1);
		expect(screen.getByText(t("agents.update.state.ready"))).toBeTruthy();

		await act(async () => {
			fireEvent.click(
				screen.getByRole("button", { name: t("agents.update.startAgain") }),
			);
		});
		await waitFor(() =>
			expect(screen.getAllByText(t("agents.update.state.updated"))).toHaveLength(2),
		);
		expect(agentUpdateBackend.startAgain).toHaveBeenCalledWith("agent-0");
		expect(agentUpdateBackend.update).toHaveBeenCalledTimes(2);
	});
});
