// @vitest-environment jsdom
import { fireEvent, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import { TERMINAL_CONNECTION_FAILURE_MESSAGE_ID } from "@/lib/terminal/state/terminalFailurePresentation";
import { remoteHmuxManagedBinding } from "@/lib/terminal/terminalBinding";
import { stopFenceFixture } from "@/test/agentFixtures";
import { StructuredTerminalView } from "./StructuredTerminalView";
import {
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

/** The pane re-renders with the started generation's binding. */
function rebindToStarted(view: ReturnType<typeof renderTerminalView>) {
	view.rerender(
		<StructuredTerminalView
			sessionId="agent-session"
			surfaceId="pane-a"
			binding={started}
		/>,
	);
}

describe("a pane's session start before attach", () => {
	beforeEach(() => {
		mocks.remoteCatalog.mockReset().mockResolvedValue(hostCatalog([]));
	});

	it("starts a session that was never created, then attaches to the started generation", async () => {
		const onRecords = installAttachMock();
		const ensureSession = vi.fn(startOnHost);
		const view = renderTerminalView({
			sessionId: "agent-session",
			binding: neverCreated,
			ensureSession,
		});

		await waitFor(() => expect(ensureSession).toHaveBeenCalledOnce());
		// The attach that waited for the start ends: its binding names no
		// generation, and a managed attach needs one.
		expect(mocks.remoteCatalog).not.toHaveBeenCalled();
		rebindToStarted(view);

		await waitFor(() => expect(mocks.attach).toHaveBeenCalledOnce());
		expect(ensureSession).toHaveBeenCalledOnce();
		await deliverViewportFrame(onRecords[0], { texts: ["claude ready"] });
		await waitFor(() =>
			expect(visibleTerminalText(view.container)).toContain("claude ready"),
		);
		expect(
			view.queryByText(t(TERMINAL_CONNECTION_FAILURE_MESSAGE_ID)),
		).toBeNull();
	});

	it("starts it again on Reconnect after a start that failed", async () => {
		const onRecords = installAttachMock();
		const missingCli = new Error("claude is not installed on RTS");
		const ensureSession = vi.fn(async (): Promise<boolean> => {
			throw missingCli;
		});
		const view = renderTerminalView({
			sessionId: "agent-session",
			binding: neverCreated,
			ensureSession,
		});

		await view.findByText(t(TERMINAL_CONNECTION_FAILURE_MESSAGE_ID));
		const failedStarts = ensureSession.mock.calls.length;
		expect(failedStarts).toBeGreaterThan(0);
		expect(mocks.remoteCatalog).not.toHaveBeenCalled();

		// The person installs the CLI on the Host, then presses Reconnect.
		ensureSession.mockImplementation(startOnHost);
		fireEvent.click(
			view.getByRole("button", { name: t("terminal.recovery.reconnect") }),
		);
		await waitFor(() =>
			expect(ensureSession).toHaveBeenCalledTimes(failedStarts + 1),
		);
		rebindToStarted(view);

		await waitFor(() => expect(mocks.attach).toHaveBeenCalledOnce());
		await deliverViewportFrame(onRecords[0], { texts: ["claude ready"] });
		await waitFor(() =>
			expect(
				view.queryByText(t(TERMINAL_CONNECTION_FAILURE_MESSAGE_ID)),
			).toBeNull(),
		);
	});

	it("attaches at once when there was nothing to start", async () => {
		mocks.remoteCatalog.mockResolvedValue(hostCatalog([createdSession]));
		installAttachMock();
		const ensureSession = vi.fn(async () => false);
		renderTerminalView({
			sessionId: "agent-session",
			binding: started,
			ensureSession,
		});

		await waitFor(() => expect(mocks.attach).toHaveBeenCalledOnce());
		expect(ensureSession).toHaveBeenCalledOnce();
	});
});
