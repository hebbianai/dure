// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { IDockviewPanelProps } from "dockview-react";
import { afterEach, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";
import { MockupPanel, type MockupPanelParams } from "./MockupPanel";

vi.mock("@/lib/ipc/files", () => ({
	readFile: async () => ({ kind: "text", content: "<p>Preview</p>" }),
}));

afterEach(() => {
	cleanup();
	useStore.setState({ agents: [] });
});

it("defaults a mockup comment to the agent in the matching Windows worktree", async () => {
	useStore.setState({
		agents: [
			agentFixture({ id: "other", name: "Other", worktreePath: "c:/work/app" }),
			agentFixture({ id: "owner", name: "Owner", worktreePath: "\\\\?\\C:\\Work\\App2" }),
		],
	});
	const props = {
		params: { path: "c:/work/app2/design/mockups/home/Header/open.html" },
		api: {
			id: "mockup",
			isVisible: true,
			onDidVisibilityChange: () => ({ dispose() {} }),
			setTitle: vi.fn(),
		},
	} as unknown as IDockviewPanelProps<MockupPanelParams>;
	render(<MockupPanel {...props} />);
	const frame = await screen.findByTitle<HTMLIFrameElement>("Header · open");
	const doc = frame.contentDocument;
	if (!doc) throw new Error("Missing preview document");
	doc.elementFromPoint = () => doc.body;
	fireEvent.click(screen.getByRole("button", { name: t("panels.mockup.pickElementHint") }));
	fireEvent.click(screen.getByRole("button", { name: t("panels.mockup.pickElementToComment") }));
	const recipient = screen.getByRole("combobox", { name: t("common.sendToAgent") });
	expect(recipient.textContent).toContain("Owner");
	expect(recipient.textContent).toContain(t("panels.mockup.thisWorktree"));
});
