// @vitest-environment jsdom
import { fireEvent, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import { TERMINAL_CONNECTION_FAILURE_MESSAGE_ID } from "@/lib/terminal/state/terminalFailurePresentation";
import type { TerminalAttachRecovery } from "@/lib/terminal/terminalAttachRecovery";
import {
	hmuxManagedBinding,
	remoteHmuxManagedBinding,
} from "@/lib/terminal/terminalBinding";
import { stopFenceFixture } from "@/test/agentFixtures";
import { StructuredTerminalView } from "./StructuredTerminalView";
import {
	attachReceipt,
	deliverViewportFrame,
	installAttachMock,
	mocks,
	registerStructuredTerminalView,
	renderTerminalView,
	resetStructuredTerminalHarness,
	restoreStructuredTerminalHarness,
	visibleTerminalText,
} from "./structuredTerminalTestHarness";

vi.mock("@/components/workspace/WorkspaceRuntimeContext", async () =>
	(
		await import("./structuredTerminalTestHarness")
	).workspaceRuntimeContextMockFactory(),
);
vi.mock("@/lib/workspace/window/largeViewReturnSourceRuntime", async () =>
	(
		await import("./structuredTerminalTestHarness")
	).largeViewReturnSourceRuntimeMockFactory(),
);
vi.mock("@/lib/workspace/window/currentWindowFocus", async () =>
	(
		await import("./structuredTerminalTestHarness")
	).currentWindowFocusMockFactory(),
);
vi.mock("@/lib/ipc", async () =>
	(await import("./structuredTerminalTestHarness")).ipcMockFactory(),
);
vi.mock("@/store", async () =>
	(await import("./structuredTerminalTestHarness")).storeMockFactory(),
);
vi.mock("@tauri-apps/plugin-clipboard-manager", async () =>
	(
		await import("./structuredTerminalTestHarness")
	).clipboardManagerMockFactory(),
);
vi.mock("@/lib/toast", async () =>
	(await import("./structuredTerminalTestHarness")).toastMockFactory(),
);
vi.mock("@/components/terminal/TerminalViewChrome", async () =>
	(
		await import("./structuredTerminalTestHarness")
	).terminalViewChromeMockFactory(),
);
vi.mock("./TerminalCanvasRenderer", async () =>
	(
		await import("./structuredTerminalTestHarness")
	).terminalCanvasRendererMockFactory(),
);

registerStructuredTerminalView(StructuredTerminalView);
beforeEach(resetStructuredTerminalHarness);
afterEach(restoreStructuredTerminalHarness);

// An SSH Agent registered by Add Agent whose start failed: the binding names
// the session its create would make, but no create ever reached the Host.
const neverCreated = remoteHmuxManagedBinding(
	"agent-session",
	"agent-workspace",
	"host-rts",
	"bridge-agent",
);

const createdSession = {
	sessionId: "agent-session",
	workspaceId: "agent-workspace",
	sessionClass: "managed",
	lifecycle: "ready",
	providerId: "claude",
	runnerPrincipal: "rts",
	runnerInstance: "runner-agent",
	channelEpoch: "1",
	hostInstanceId: "host-agent",
	terminalEpoch: "terminal-a",
	supportedProtocol: {
		minimum: { major: 1, minor: 0 },
		maximum: { major: 1, minor: 0 },
	},
	capabilities: ["terminal_state_binary_v1"],
};

function hostCatalog(sessions: readonly unknown[]) {
	return { schemaVersion: 1, hostId: "host-rts", sessions };
}

// The binding the pane passes once the start's receipt is committed: the same
// session, now fenced to the generation the Host made.
const started = remoteHmuxManagedBinding(
	"agent-session",
	"agent-workspace",
	"host-rts",
	"bridge-agent",
	"agent-session",
	stopFenceFixture({
		runnerPrincipal: "rts",
		runnerInstance: "runner-agent",
		channelEpoch: "1",
		hostInstanceId: "host-agent",
		terminalEpoch: "terminal-a",
	}),
);

/** What the pane's start does: the Host lists the session afterwards. */
async function startOnHost() {
	mocks.remoteCatalog.mockResolvedValue(hostCatalog([createdSession]));
	return true;
}

function paneRecovery(
	startSession?: () => Promise<boolean>,
): TerminalAttachRecovery {
	return {
		ownerKey: "agent-a",
		intent: "start_fresh",
		resume: vi.fn(async () => undefined),
		context: "agent=agent-a",
		...(startSession ? { startSession } : {}),
	};
}

/** The pane re-renders with the started generation's binding. */
function rebindToStarted(view: ReturnType<typeof renderTerminalView>) {
	view.rerender(
		<StructuredTerminalView
			sessionId="agent-session"
			surfaceId="pane-a"
			binding={started}
			attachRecovery={paneRecovery()}
		/>,
	);
}

function pressReconnect(view: ReturnType<typeof renderTerminalView>) {
	fireEvent.click(
		view.getByRole("button", { name: t("terminal.recovery.reconnect") }),
	);
}

describe("Start fresh of a local pane whose session was never created", () => {
	it("shows the started session alone, without the earlier failure", async () => {
		let records: (record: ArrayBuffer) => void = () => {};
		mocks.attach
			.mockRejectedValueOnce({
				code: "session_not_found",
				message: "session was not found",
				retryDirective: "never",
			})
			.mockImplementation(async (request) => {
				records = request.onRecord;
				return attachReceipt();
			});
		const recovery = paneRecovery();
		const local = (stopFence?: ReturnType<typeof stopFenceFixture>) =>
			hmuxManagedBinding(
				"agent-session",
				"agent-workspace",
				undefined,
				undefined,
				stopFence,
			);
		const view = renderTerminalView({
			sessionId: "agent-session",
			binding: local(),
			attachRecovery: recovery,
		});
		fireEvent.click(
			await view.findByRole("button", {
				name: t("agents.conversation.startFresh"),
			}),
		);
		await waitFor(() => expect(recovery.resume).toHaveBeenCalledOnce());
		expect(view.queryByText(t("common.restarting"))).not.toBeNull();

		// The start keeps the session's ID and gives it its first generation.
		view.rerender(
			<StructuredTerminalView
				sessionId="agent-session"
				surfaceId="pane-a"
				binding={local(stopFenceFixture())}
				attachRecovery={recovery}
			/>,
		);
		await waitFor(() => expect(mocks.attach).toHaveBeenCalledTimes(2));
		await deliverViewportFrame(records, { texts: ["claude ready"] });

		await waitFor(() =>
			expect(visibleTerminalText(view.container)).toContain("claude ready"),
		);
		expect(view.queryByText(t("common.restarting"))).toBeNull();
	});
});

describe("a pane whose session's Host process is gone", () => {
	it.each([
		["resume", "terminal.recovery.resume"],
		["start_fresh", "agents.conversation.startFresh"],
	] as const)("offers %s, not Reconnect, and doesn't say the session ended", async (intent, label) => {
		mocks.remoteCatalog.mockResolvedValue(
			hostCatalog([{ ...createdSession, hostLiveness: "absent" }]),
		);
		const view = renderTerminalView({
			sessionId: "agent-session",
			binding: started,
			attachRecovery: { ...paneRecovery(), intent },
		});
		await view.findByRole("button", { name: t(label) });
		expect(
			view.queryByRole("button", { name: t("terminal.recovery.reconnect") }),
		).toBeNull();
		expect(view.queryByText(t("terminal.failure.connection"))).not.toBeNull();
	});
});

describe("Reconnect of a pane whose session was never created", () => {
	beforeEach(() => {
		mocks.remoteCatalog.mockReset().mockResolvedValue(hostCatalog([]));
	});

	it("opens without starting it, then Reconnect starts it and the started generation attaches", async () => {
		const onRecords = installAttachMock();
		const startSession = vi.fn(startOnHost);
		const view = renderTerminalView({
			sessionId: "agent-session",
			binding: neverCreated,
			attachRecovery: paneRecovery(startSession),
		});

		// A mount only attaches: a spawn opens its pane before its own create.
		await view.findByText(t(TERMINAL_CONNECTION_FAILURE_MESSAGE_ID));
		expect(startSession).not.toHaveBeenCalled();
		expect(mocks.attach).not.toHaveBeenCalled();

		pressReconnect(view);
		await waitFor(() => expect(startSession).toHaveBeenCalledOnce());
		rebindToStarted(view);

		await waitFor(() => expect(mocks.attach).toHaveBeenCalledOnce());
		await deliverViewportFrame(onRecords[0], { texts: ["claude ready"] });
		await waitFor(() =>
			expect(visibleTerminalText(view.container)).toContain("claude ready"),
		);
		expect(
			view.queryByText(t(TERMINAL_CONNECTION_FAILURE_MESSAGE_ID)),
		).toBeNull();
		expect(startSession).toHaveBeenCalledOnce();
	});

	it("keeps Reconnect after a start that failed, and starts it again", async () => {
		installAttachMock();
		const missingCli = new Error("claude is not installed on RTS");
		const startSession = vi.fn(async (): Promise<boolean> => {
			throw missingCli;
		});
		const view = renderTerminalView({
			sessionId: "agent-session",
			binding: neverCreated,
			attachRecovery: paneRecovery(startSession),
		});
		await view.findByText(t(TERMINAL_CONNECTION_FAILURE_MESSAGE_ID));

		pressReconnect(view);
		await waitFor(() => expect(startSession).toHaveBeenCalledOnce());
		const { writeText } = await import("@tauri-apps/plugin-clipboard-manager");
		fireEvent.click(
			await view.findByRole("button", { name: t("common.copyErrorDetails") }),
		);
		await waitFor(() =>
			expect(vi.mocked(writeText)).toHaveBeenLastCalledWith(
				expect.stringContaining("claude is not installed on RTS"),
			),
		);

		// The person installs the CLI on the Host, then presses Reconnect again.
		startSession.mockImplementation(startOnHost);
		pressReconnect(view);
		await waitFor(() => expect(startSession).toHaveBeenCalledTimes(2));
		rebindToStarted(view);
		await waitFor(() => expect(mocks.attach).toHaveBeenCalledOnce());
	});

	it("attaches again when there was nothing to start", async () => {
		installAttachMock();
		const startSession = vi.fn(async () => false);
		const view = renderTerminalView({
			sessionId: "agent-session",
			binding: neverCreated,
			attachRecovery: paneRecovery(startSession),
		});
		await view.findByText(t(TERMINAL_CONNECTION_FAILURE_MESSAGE_ID));
		const catalogReads = mocks.remoteCatalog.mock.calls.length;
		mocks.remoteCatalog.mockResolvedValue(hostCatalog([createdSession]));

		pressReconnect(view);
		await waitFor(() =>
			expect(mocks.remoteCatalog.mock.calls.length).toBeGreaterThan(
				catalogReads,
			),
		);
		expect(startSession).toHaveBeenCalledOnce();
	});
});
