// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { createDockview } from "dockview-react";
import { expect, it, vi } from "vitest";
import { SpacesPane } from "@/components/spaces/SpacesPane";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { WorkConversationList } from "@/components/work/WorkConversationList";
import { WorkSideAbout } from "@/components/work/WorkSideAbout";
import { useWorkConversations } from "@/components/work/useWorkConversations";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { HmuxStructuredTerminalAttachError } from "@/lib/hmux/failure/structuredTerminalAttachFailure";
import { t } from "@/lib/i18n";
import { closeSpacePanes } from "@/lib/spaces/closeSpacePanes";
import {
	registerDockview,
	unregisterDockview,
} from "@/lib/workspace/dock/dockRegistry";
import { installPaneRemovalCleanup } from "@/lib/workspace/pane/paneRemovalCleanup";
import { durableAppStorage, useStore } from "@/store";
import { stopFenceFixture } from "@/test/agentFixtures";

const host = {
	id: "studio",
	name: "Studio",
	host: "studio.test",
	user: "user",
	auth: "auto",
	port: 22,
} as const;
const project = {
	id: "repo",
	name: "Repo",
	path: "/repo",
	isRepo: true,
	kind: "ssh",
	sshHostId: host.id,
} as const;
const space = { id: "there", name: "There" };
const trust = {
	schemaVersion: 1,
	hostId: host.id,
	hostKeyFingerprints: ["SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"],
};
const create = vi.fn(
	async ({ sessionId, workspaceId, idempotencyKey, bridgeNonce }) => ({
		state: "current",
		receipt: {
			idempotencyKey,
			bridgeNonce,
			outcome: "created",
			session: {
				sessionId,
				workspaceId,
				sessionClass: "managed",
				lifecycle: "ready",
				...stopFenceFixture(),
			},
		},
	}),
);
const stop = vi.fn(async (_request: unknown) => ({ outcome: "stopped" }));

vi.mock("@tauri-apps/api/window", () => ({
	getCurrentWindow: () => ({ label: "main" }),
}));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
	getCurrentWebviewWindow: () => ({ label: "main" }),
}));
vi.mock("@tauri-apps/api/core", async (original) => ({
	...(await original<object>()),
	invoke: vi.fn(async (command) => {
		if (command === "dure_backend_profiles")
			return { schemaVersion: 1, profiles: [] };
		throw new Error(command);
	}),
}));
vi.mock("@/lib/settings/providerLaunchDefaults", async (original) => ({
	...(await original<object>()),
	ensureProviderLaunchDefaultsProjection: async () => {},
}));
vi.mock("@/lib/agents/remoteAccountOverlay", () => ({
	preflightRemoteAccountLaunch: async () => {},
}));
vi.mock("@/lib/ipc", async (original) => ({
	...(await original<object>()),
	remoteHmuxKnownHostTrust: async () => trust,
	remoteHmuxManagedCreateAdvance: (request: Parameters<typeof create>[0]) =>
		create(request),
	remoteHmuxCatalog: async () => {
		throw new HmuxStructuredTerminalAttachError({
			code: "hmux_session_exited",
			message: "remote_hmux_session_exited",
			retryDirective: "never",
		});
	},
	prepareTrustedSshTarget: async () => ({ ...host, ...trust }),
	reconcileManagedCreateChainStop: async () => null,
	remoteHmuxManagedCreateChainStop: (request: unknown) => stop(request),
}));

function AboutSelection() {
	const agent = useWorkConversations().selected?.agent?.app;
	return agent && <WorkSideAbout agent={agent} />;
}

it.each([
	["fresh", undefined],
	["in its conversation", "thread-1"],
] as const)(
	"keeps a backendless SSH agent after pane close, resumes it %s and stops it in Work",
	async (_, conversationId) => {
		vi.clearAllMocks();
		const api = createDockview(document.createElement("div"), {
			createComponent: () => ({
				element: document.createElement("div"),
				init() {},
			}),
		});
		registerDockview(space.id, api);
		try {
			api.layout(800, 500);
			installPaneRemovalCleanup(api, {
				desktopId: space.id,
				replacingPanes: () => false,
			});
			useStore.setState({
				projects: [project],
				sshHosts: [host],
				spaces: [space],
				desktops: [space],
				activeSpaceId: space.id,
				activeDesktopId: space.id,
				agents: [],
				layouts: {},
			});
			await durableAppStorage.flush();
			api.addPanel({
				id: "shell",
				component: "ssh",
				params: { hostId: host.id, cwd: project.path, sessionId: "shell" },
			});
			const sidebar = render(<SpacesPane />);
			const buttons = screen.getAllByRole("button", {
				name: t("spaces.desktop.addTo", { name: space.name }),
			});
			expect(buttons).toHaveLength(2);
			fireEvent.keyDown(buttons[conversationId ? 0 : 1], { key: "Enter" });
			const start = await screen.findByRole("menuitem", {
				name: t("common.startNewAgent"),
			});
			fireEvent.keyDown(start, { key: "ArrowRight" });
			const provider = await screen.findByRole("menuitem", { name: "Codex" });
			const widths = provider
				.closest('[role="menu"]')
				?.className.split(/\s+/)
				.filter((name) => /^(min-|max-)?w-/.test(name));
			expect(widths).toEqual(["w-max", "min-w-56", "max-w-[calc(100vw-1rem)]"]);
			fireEvent.click(provider);
			await waitFor(() => expect(api.activePanel?.api.component).toBe("agent"));
			sidebar.unmount();
			expect(create).toHaveBeenCalledOnce();
			const [agent] = useStore.getState().agents;
			expect(agent.runtimeBinding).toMatchObject({
				source: "ssh",
				hostId: host.id,
				stopFence: stopFenceFixture(),
			});
			expect(agent.runtimeBinding).not.toHaveProperty("backendProfileId");
			const panelId = api.activePanel!.id;
			expect(api.activePanel!.params?.agentRef.agentId).toBe(agent.id);
			const closed = await closeSpacePanes([
				{ desktopId: space.id, panelId, kind: "agent", agentId: agent.id },
			]);
			expect(closed.failed).toEqual([]);
			expect(api.getPanel(panelId)).toBeUndefined();
			expect(useStore.getState().agents).toEqual([agent]);
			expect(stop).not.toHaveBeenCalled();

			const display = (state: "waiting" | "exited") =>
				act(() =>
					useAgentAttention.setState({ displayStates: { [agent.id]: state } }),
				);
			display("waiting");
			render(<WorkConversationList />);
			expect(await screen.findByText("repo")).toBeTruthy();
			if (conversationId) {
				act(() =>
					useStore.setState({ agents: [{ ...agent, conversationId }] }),
				);
			}
			display("exited");
			expect(screen.queryByText("repo")).toBeNull();
			fireEvent.click(
				screen.getByRole("button", { name: t("work.conversations.search") }),
			);
			fireEvent.change(
				screen.getByLabelText(t("work.conversations.search"), {
					selector: "input",
				}),
				{ target: { value: "repo" } },
			);
			fireEvent.click((await screen.findByText("repo")).closest("button")!);
			fireEvent.click(
				await screen.findByRole("button", { name: t("common.resumeContinue") }),
			);
			await waitFor(() => expect(create).toHaveBeenCalledTimes(2));
			const [resumed] = useStore.getState().agents;
			expect(resumed.id).toBe(agent.id);
			expect(resumed.sessionId).not.toBe(agent.sessionId);
			expect(create).toHaveBeenLastCalledWith(
				expect.objectContaining({
					target: expect.objectContaining({ hostId: host.id }),
					cwd: project.path,
					sessionId: resumed.sessionId,
					...(conversationId ? { conversationId } : {}),
				}),
			);
			display("waiting");
			render(<AboutSelection />);
			fireEvent.click(
				await screen.findByRole("button", { name: t("work.side.about.stop") }),
			);
			await waitFor(() =>
				expect(stop).toHaveBeenCalledExactlyOnceWith(
					expect.objectContaining({
						target: expect.objectContaining({ hostId: host.id }),
						sessionId: resumed.sessionId,
						idempotencyKey: create.mock.calls[1][0].idempotencyKey,
					}),
				),
			);
			expect(
				await screen.findByRole("button", { name: t("common.resumeContinue") }),
			).toBeTruthy();
			expect(useStore.getState().agents).toEqual([resumed]);
		} finally {
			cleanup();
			useWorkConversationStore.getState().search(null);
			unregisterDockview(space.id, api);
			api.dispose();
		}
	},
);
