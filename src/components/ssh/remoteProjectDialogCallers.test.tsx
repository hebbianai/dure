// @vitest-environment jsdom
// Who may close the remote folder browser to show a terminal: a caller with
// nothing underneath, never one with a form that would lose what was filled in.
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ dialog: vi.fn(), form: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(async () => null) }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn(), message: vi.fn() }));
vi.mock("@/components/ssh/SshHostDialogs", () => ({
	AddSshHostDialog: () => null,
	AddRemoteProjectDialog: (props: Record<string, unknown>) => {
		mocks.dialog(props);
		return <div>folder browser</div>;
	},
}));
vi.mock("@/components/agents/addAgent/AddAgentBody", () => ({
	AddAgentBody: (props: Record<string, unknown>) => {
		mocks.form(props);
		return <div>agent form</div>;
	},
}));

import { WorktreeAgentDialog } from "@/components/agents/WorktreeAgentDialog";
import { SshPane } from "@/components/ssh/SshPane";
import { setLang } from "@/lib/i18n";
import { useStore } from "@/store";

beforeEach(() => {
	setLang("en");
	vi.clearAllMocks();
	useStore.setState({
		projects: [],
		agents: [],
		sshHosts: [{ id: "h", registrationGeneration: "g", name: "db", host: "h.test", port: 22, user: "dev", auth: "auto" }],
	});
});
afterEach(cleanup);

it("the Remote Explorer lets it leave, and is done with it then", async () => {
	render(<SshPane />);
	fireEvent.contextMenu(await screen.findByText("db"));
	fireEvent.click(await screen.findByText("Add remote project"));
	await screen.findByText("folder browser");
	const onLeave = mocks.dialog.mock.lastCall?.[0].onLeave;
	expect(onLeave).toBeTypeOf("function");
	act(() => onLeave());
	await waitFor(() => expect(screen.queryByText("folder browser")).toBeNull());
});

it("the new-agent form keeps what was filled in", async () => {
	render(<WorktreeAgentDialog desktopId="space-a" onClose={vi.fn()} />);
	await waitFor(() => expect(mocks.form).toHaveBeenCalled());
	act(() => mocks.form.mock.lastCall?.[0].onBrowse("h"));
	await screen.findByText("folder browser");
	expect(mocks.dialog.mock.lastCall?.[0]).not.toHaveProperty("onLeave");
});
