// @vitest-environment jsdom

import { cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { WorktreeAgentDialog } from "./WorktreeAgentDialog";
import { useComposerDrafts } from "@/lib/team/composerDrafts";
import { NEW_AGENT_DRAFT } from "@/lib/work/newAgentDraft";

const mocks = vi.hoisted(() => ({ show: vi.fn(), change: vi.fn() }));
vi.mock("@/components/work/useWorkNew", () => ({
	useWorkNew: () => ({
		...mocks,
		projects: [{ id: "cedar", path: "/work/cedar", sshHostId: "server" }],
	}),
}));

beforeEach(() => {
	vi.clearAllMocks();
	useComposerDrafts.setState({ drafts: new Map() });
});
afterEach(cleanup);

describe("existing Add Agent callers open New", () => {
	it("opens Work without a separate form or an invented Home project", () => {
		const onClose = vi.fn();
		const { container } = render(
			<WorktreeAgentDialog desktopId="desktop-1" onClose={onClose} />,
		);
		expect(mocks.show).toHaveBeenCalledOnce();
		expect(mocks.change).toHaveBeenCalledWith({});
		expect(onClose).toHaveBeenCalledOnce();
		expect(container.childElementCount).toBe(0);
	});
	it("carries the caller's folder, computer and provider into an empty New draft", () => {
		render(
			<WorktreeAgentDialog
				desktopId="desktop-1"
				onClose={vi.fn()}
				host={{ id: "server", name: "Build server" }}
				initialPath="/work/cedar"
				initialProvider="codex"
			/>,
		);
		expect(mocks.change).toHaveBeenCalledWith({
			hostId: "server",
			provider: "codex",
			projectId: "cedar",
			folderPath: "/work/cedar",
		});
	});
	it("preserves the choices of a draft already in progress", () => {
		useComposerDrafts
			.getState()
			.change(NEW_AGENT_DRAFT, () => ({ body: "Keep my note" }));
		render(
			<WorktreeAgentDialog
				desktopId="desktop-1"
				onClose={vi.fn()}
				initialPath="/work/elsewhere"
				initialProvider="claude"
			/>,
		);
		expect(mocks.show).toHaveBeenCalledOnce();
		expect(mocks.change).not.toHaveBeenCalled();
	});
});
