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
vi.mock("@/components/work/WorkNewRecovery", () => ({ WorkNewRecovery: () => null }));
vi.mock("@/components/work/WorkNewRunLine", () => ({ WorkNewRunLine: () => null }));
vi.mock("@/components/work/useNewAgentName", () => ({ useNewAgentName: () => "note" }));
vi.mock("@/components/work/useWorkNew", async () => {
    const { useWorkNewStore } = await import("@/lib/work/workNewStore");
    return { useWorkNew: () => ({ ...useWorkNewStore(), projects: [], hosts: [], conversations: { rows: [] }, show: vi.fn() }) };
});
import { WorkNewComposer } from "@/components/work/WorkNewComposer";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useComposerDrafts, draftAt } from "@/lib/team/composerDrafts";
import { NEW_AGENT_DRAFT } from "@/lib/work/newAgentDraft";
import { SshHostsSection } from "@/components/settings/SshHostsSection";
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

it("Settings → Servers lets it leave, and closes the dialog and settings when it does", async () => {
	const onClose = vi.fn();
	render(<SshHostsSection onClose={onClose} />);
	fireEvent.click(await screen.findByRole("button", { name: "Add remote project: db" }));
	await screen.findByText("folder browser");
	const onLeave = mocks.dialog.mock.lastCall?.[0].onLeave;
	expect(onLeave).toBeTypeOf("function");
	act(() => onLeave());
	await waitFor(() => expect(screen.queryByText("folder browser")).toBeNull());
	expect(onClose).toHaveBeenCalledOnce();
});

it("the New box keeps its note when its remote folder browser closes", async () => {
    useWorkNewStore.setState({ open: true, attempt: null, choices: { projectId: null, hostId: "h", provider: "codex", accountId: null, model: null, effort: null, permission: "inherit", name: null, reportsTo: null } });
    useComposerDrafts.getState().change(NEW_AGENT_DRAFT, () => ({ body: "Keep this note" }));
    render(<WorkNewComposer />);
    fireEvent.click(screen.getByRole("button", { name: "Choose folder…" }));
    await screen.findByText("folder browser");
    expect(mocks.dialog.mock.lastCall?.[0]).not.toHaveProperty("onLeave");
    act(() => mocks.dialog.mock.lastCall?.[0].onClose());
    expect(draftAt(useComposerDrafts.getState(), NEW_AGENT_DRAFT).body).toBe("Keep this note");
    expect(screen.queryByText("folder browser")).toBeNull();
});
