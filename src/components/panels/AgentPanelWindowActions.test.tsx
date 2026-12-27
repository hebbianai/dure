// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";
import type { Agent, Project } from "@/types";

const mocks = vi.hoisted(() => ({
	openAgentDiffWindow: vi.fn(),
	openSourceControlWindow: vi.fn(),
	gitAvailability: vi.fn(),
	localRepositoryStatus: vi.fn(),
}));

vi.mock("@/lib/workspace/window/windows", () => mocks);
vi.mock("@/components/scm/useGitAvailability", () => ({
	useGitAvailability: mocks.gitAvailability,
}));
vi.mock("@/lib/ipc/git", async (actual) => ({
	...(await actual<typeof import("@/lib/ipc/git")>()),
	localRepositoryStatus: mocks.localRepositoryStatus,
}));

const project: Project = {
	id: "project-1",
	name: "Project",
	path: "/repo",
	kind: "local",
	isRepo: true,
};

beforeEach(() => {
	mocks.gitAvailability.mockReturnValue({ state: { status: "available" } });
	mocks.localRepositoryStatus.mockResolvedValue({
		status: "unknown",
		detail: "not read in this test",
	});
});

import { AgentPanelWindowActions } from "@/components/panels/AgentPanelWindowActions";

function agent(): Agent {
	return agentFixture({ displayName: "UI polish" });
}

/** The pane as its toolbar mounts it: with the project the store holds now,
 * whose repository answer the store keeps. */
function PaneOfStoredProject() {
	const stored = useStore((state) => state.projects[0]);
	return <AgentPanelWindowActions agent={agent()} project={stored} />;
}

function storeProject(registered: Project): void {
	useStore.setState({
		projects: [registered],
		observeProjectRepository: async (observed, isRepo) => {
			useStore.setState(({ projects }) => ({
				projects: projects.map((it) =>
					it.id === observed.id ? { ...it, isRepo } : it,
				),
			}));
		},
	});
}

const { projects: initialProjects, observeProjectRepository: initialObserve } =
	useStore.getState();

afterEach(() => {
	cleanup();
	vi.clearAllMocks();
	useStore.setState({
		projects: initialProjects,
		observeProjectRepository: initialObserve,
	});
});

describe("AgentPanelWindowActions", () => {
	it("omits Git controls for an ordinary folder", () => {
		render(
			<AgentPanelWindowActions
				agent={agent()}
				project={{ ...project, isRepo: false }}
			/>,
		);
		expect(screen.queryAllByRole("button")).toHaveLength(0);
		expect(mocks.gitAvailability).toHaveBeenCalledWith(null, false);
	});

	it("gains the launchers when the folder it opens on became a repository after it was registered", async () => {
		mocks.localRepositoryStatus.mockResolvedValue({ status: "repository" });
		storeProject({ ...project, isRepo: false });
		render(<PaneOfStoredProject />);
		expect(mocks.localRepositoryStatus).toHaveBeenCalledWith("/repo");
		await waitFor(() => expect(screen.getAllByRole("button")).toHaveLength(2));
		fireEvent.click(screen.getAllByRole("button")[0]);
		expect(mocks.openAgentDiffWindow).toHaveBeenCalledWith("agent-1", "UI polish");
	});

	it("loses the launchers when the repository it opens on is now an ordinary folder", async () => {
		mocks.localRepositoryStatus.mockResolvedValue({ status: "not_repository" });
		storeProject(project);
		render(<PaneOfStoredProject />);
		expect(screen.getAllByRole("button")).toHaveLength(2);
		await waitFor(() => expect(screen.queryAllByRole("button")).toHaveLength(0));
	});

	it("reads a server's folder on no computer but that server", () => {
		render(
			<AgentPanelWindowActions
				agent={agent()}
				project={{ ...project, kind: "ssh", sshHostId: "remote-1" }}
			/>,
		);
		expect(mocks.localRepositoryStatus).not.toHaveBeenCalled();
	});

	it.each(["missing", "unknown", "checking"])(
		"omits Git controls when Git is %s",
		(status) => {
			mocks.gitAvailability.mockReturnValue({ state: { status } });
			render(
				<AgentPanelWindowActions agent={agent()} project={project} />,
			);
			expect(screen.queryAllByRole("button")).toHaveLength(0);
		},
	);

	it("checks the selected SSH host independently from local Git", () => {
		render(
			<AgentPanelWindowActions
				agent={agent()}
				project={{ ...project, kind: "ssh", sshHostId: "remote-1" }}
			/>,
		);
		expect(mocks.gitAvailability).toHaveBeenCalledWith("remote-1", true);
		fireEvent.click(screen.getAllByRole("button")[1]);
		expect(mocks.openSourceControlWindow).toHaveBeenCalledOnce();
	});

	it("shows the launchers without change counts", () => {
		render(
			<AgentPanelWindowActions agent={agent()} project={project} />,
		);
		const [diff, branch] = screen.getAllByRole("button");
		expect(diff.getAttribute("aria-label")).toBe(
			t("panels.agent.window.openDiff"),
		);
		expect(branch.getAttribute("aria-label")).toBe(
			t("panels.agent.window.openSourceControl"),
		);
		expect(diff.textContent).toBe("");
		expect(branch.textContent).toBe("");
	});

	it("keeps diff and source-control launchers in the secondary toolbar", () => {
		const target = agent();
		render(
			<AgentPanelWindowActions agent={target} project={project} />,
		);

		const buttons = screen.getAllByRole("button");
		expect(buttons).toHaveLength(2);
		expect(buttons[0].getAttribute("aria-label")).toContain("diff");

		fireEvent.click(buttons[0]);
		expect(mocks.openAgentDiffWindow).toHaveBeenCalledWith(
			"agent-1",
			"UI polish",
		);
	});

	it("opens the diff window of an SSH worktree, like a local one", () => {
		render(
			<AgentPanelWindowActions
				agent={agent()}
				project={{ ...project, kind: "ssh", sshHostId: "remote-1" }}
			/>,
		);
		const buttons = screen.getAllByRole("button");
		expect(buttons).toHaveLength(2);
		fireEvent.click(buttons[0]);
		expect(mocks.openAgentDiffWindow).toHaveBeenCalledWith("agent-1", "UI polish");
	});
});
