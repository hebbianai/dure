// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import { agentFixture } from "@/test/agentFixtures";
import type { Agent, Project } from "@/types";

const mocks = vi.hoisted(() => ({
	openAgentDiffWindow: vi.fn(),
	openSourceControlWindow: vi.fn(),
	gitAvailability: vi.fn(),
}));

vi.mock("@/lib/workspace/window/windows", () => mocks);
vi.mock("@/components/scm/useGitAvailability", () => ({
	useGitAvailability: mocks.gitAvailability,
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
});

import { AgentPanelWindowActions } from "@/components/panels/AgentPanelWindowActions";

function agent(): Agent {
	return agentFixture({ displayName: "UI polish" });
}

afterEach(() => {
	cleanup();
	vi.clearAllMocks();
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
