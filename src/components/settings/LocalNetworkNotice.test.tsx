// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { t, setLang, currentLang } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { registerOpenModal } from "@/lib/ui/modalPresence";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import { DEFAULT_UI_PREFS, useStore } from "@/store";
import type { Agent } from "@/types";

const statusMock = vi.fn();
const requestMock = vi.fn();
const openPrivacyPaneMock = vi.fn(async (_pane: string) => {});
const telemetryStateMock = vi.fn();

vi.mock("@/lib/ipc/macosLocalNetwork", () => ({
	macosLocalNetworkStatus: () => statusMock(),
	requestMacosLocalNetwork: () => requestMock(),
}));

vi.mock("@/lib/ipc", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc")>()),
	openPrivacyPane: (pane: string) => openPrivacyPaneMock(pane),
}));

vi.mock("@/lib/ipc/telemetry", () => ({
	telemetryState: () => telemetryStateMock(),
	telemetrySetChoice: vi.fn(),
}));

import { LocalNetworkNotice } from "@/components/settings/LocalNetworkNotice";
import { Toaster } from "@/components/Toaster";
import { useLocalNetworkNotice } from "@/lib/settings/useLocalNetworkNotice";

const LOCAL_AGENT: Agent = {
	id: "agent-local-1",
	name: "local-worker",
	provider: "claude",
	projectId: "proj-1",
	worktreePath: "/tmp/repo",
	branch: "main",
	sessionId: "sess-1",
	sessionKind: "pty",
	runtimeBinding: {
		schemaVersion: 1,
		runtime: "hmux_managed_v1",
		source: "local",
		hostId: "local",
		sessionId: "sess-1",
		workspaceId: "ws-1",
	},
};

function Harness({ enabled = true }: { enabled?: boolean }) {
	const notice = useLocalNetworkNotice(enabled);
	return <LocalNetworkNotice notice={notice} />;
}

let previousLang = currentLang();

beforeEach(() => {
	previousLang = currentLang();
	setLang("en");
	setDesktopPlatform("macos");
	statusMock.mockReset();
	requestMock.mockReset();
	openPrivacyPaneMock.mockClear();
	telemetryStateMock.mockReset();
	telemetryStateMock.mockResolvedValue({ effective: "pending", choice: null });
	useBackendCompatibilityStore.setState({
		localBackend: {
			profileId: "local",
			remote: null,
			kind: "current",
			version: "0.3.109",
		},
		backends: [],
		profiles: [],
	});
	useStore.setState({
		agents: [LOCAL_AGENT],
		layouts: {},
		projects: [{ id: "proj-1", name: "repo", path: "/tmp/repo", kind: "local", isRepo: true }],
		uiPrefs: { ...DEFAULT_UI_PREFS, onboardingDismissed: true },
	});
});

afterEach(() => {
	cleanup();
	setLang(previousLang);
	setDesktopPlatform("linux");
	useBackendCompatibilityStore.setState({
		localBackend: null,
		backends: [],
		profiles: [],
	});
	useStore.setState({
		agents: [],
		layouts: {},
		projects: [],
		uiPrefs: { ...DEFAULT_UI_PREFS },
	});
});

describe("LocalNetworkNotice (#4060 Slice 3)", () => {
	it("shows once on macOS under starter with a local agent, says only the benefit, and uses Continue (not Allow)", async () => {
		statusMock.mockResolvedValue({ underStarter: true });
		render(<Harness />);

		expect(
			await screen.findByText(t("settings.macosPerms.localNetworkNotice.title")),
		).toBeTruthy();
		expect(
			screen.getByText(t("settings.macosPerms.localNetworkNotice.body")),
		).toBeTruthy();
		expect(screen.getByRole("button", { name: "Continue" })).toBeTruthy();
		expect(screen.queryByRole("button", { name: "Allow" })).toBeNull();
		expect(screen.queryByText(/Don't Allow/)).toBeNull();
		expect(screen.queryByText(/System Settings/)).toBeNull();
	});

	it("does not show on non-macOS, without local work, or when backend is not under the starter", async () => {
		statusMock.mockResolvedValue({ underStarter: true });

		setDesktopPlatform("linux");
		render(<Harness />);
		await new Promise((r) => setTimeout(r, 10));
		expect(screen.queryByRole("heading")).toBeNull();
		expect(statusMock).not.toHaveBeenCalled();
		cleanup();

		setDesktopPlatform("macos");
		useStore.setState({ agents: [], layouts: {} });
		render(<Harness />);
		await new Promise((r) => setTimeout(r, 10));
		expect(screen.queryByRole("heading")).toBeNull();
		expect(statusMock).not.toHaveBeenCalled();
		cleanup();

		useStore.setState({ agents: [LOCAL_AGENT] });
		statusMock.mockResolvedValue({ underStarter: false });
		render(<Harness />);
		await waitFor(() => expect(statusMock).toHaveBeenCalledTimes(1));
		expect(screen.queryByRole("heading")).toBeNull();
	});

	it("treats Not now as final and does not return on next launch", async () => {
		statusMock.mockResolvedValue({ underStarter: true });
		render(<Harness />);

		fireEvent.click(
			await screen.findByRole("button", {
				name: t("settings.macosPerms.localNetworkNotice.notNow"),
			}),
		);
		expect(useStore.getState().uiPrefs.localNetworkNoticeAnswered).toBe(true);
		expect(screen.queryByRole("heading")).toBeNull();
		cleanup();

		statusMock.mockClear();
		render(<Harness />);
		await new Promise((r) => setTimeout(r, 10));
		expect(statusMock).not.toHaveBeenCalled();
		expect(screen.queryByRole("heading")).toBeNull();
	});

	it("closes immediately after Continue when the packet went out (already allowed)", async () => {
		statusMock.mockResolvedValue({ underStarter: true });
		requestMock.mockResolvedValue({ underStarter: true, sent: true });
		render(<Harness />);

		fireEvent.click(
			await screen.findByRole("button", {
				name: t("settings.macosPerms.localNetworkNotice.continue"),
			}),
		);
		await waitFor(() => expect(requestMock).toHaveBeenCalledTimes(1));
		expect(useStore.getState().uiPrefs.localNetworkNoticeAnswered).toBe(true);
		await waitFor(() => expect(screen.queryByRole("heading")).toBeNull());
	});

	it("stays with the recovery line (each Dure entry) and Open Settings after Continue when the packet did not go out", async () => {
		statusMock.mockResolvedValue({ underStarter: true });
		requestMock.mockResolvedValue({ underStarter: true, sent: false });
		render(<Harness />);

		fireEvent.click(
			await screen.findByRole("button", {
				name: t("settings.macosPerms.localNetworkNotice.continue"),
			}),
		);
		const note = await screen.findByText(
			t("settings.macosPerms.localNetworkNotice.openSettingsNote"),
		);
		expect(note.textContent).toContain("each Dure entry");
		expect(note.textContent).toContain(
			"System Settings → Privacy & Security → Local Network",
		);
		expect(useStore.getState().uiPrefs.localNetworkNoticeAnswered).toBe(true);

		fireEvent.click(
			screen.getByRole("button", { name: t("common.openSettings") }),
		);
		expect(openPrivacyPaneMock).toHaveBeenCalledWith("Privacy_LocalNetwork");

		fireEvent.click(screen.getByRole("button", { name: t("common.close") }));
		expect(screen.queryByRole("heading")).toBeNull();
	});

	it("keeps the notice retryable without marking answered if the backend request fails", async () => {
		statusMock.mockResolvedValue({ underStarter: true });
		requestMock.mockRejectedValueOnce(new Error("transport_failed"));
		render(<Harness />);

		fireEvent.click(
			await screen.findByRole("button", {
				name: t("settings.macosPerms.localNetworkNotice.continue"),
			}),
		);
		expect(
			await screen.findByText(
				t("settings.macosPerms.localNetworkNotice.failed"),
			),
		).toBeTruthy();
		expect(useStore.getState().uiPrefs.localNetworkNoticeAnswered).toBeUndefined();
	});

	it("hides TelemetryNotice in Toaster while LocalNetworkNotice is showing", async () => {
		statusMock.mockResolvedValue({ underStarter: true });
		render(<Toaster brief={false} />);

		expect(
			await screen.findByText(t("settings.macosPerms.localNetworkNotice.title")),
		).toBeTruthy();
		expect(screen.queryByText(t("settings.privacy.notice.title"))).toBeNull();

		fireEvent.click(
			screen.getByRole("button", {
				name: t("settings.macosPerms.localNetworkNotice.notNow"),
			}),
		);
		expect(
			await screen.findByText(t("settings.privacy.notice.title")),
		).toBeTruthy();
	});

	it("closes without marking answered if Continue finds the backend is no longer under the starter", async () => {
		statusMock.mockResolvedValue({ underStarter: true });
		requestMock.mockResolvedValue({ underStarter: false, sent: false });
		render(<Harness />);

		fireEvent.click(
			await screen.findByRole("button", {
				name: t("settings.macosPerms.localNetworkNotice.continue"),
			}),
		);
		await waitFor(() => expect(requestMock).toHaveBeenCalledTimes(1));
		await waitFor(() => expect(screen.queryByRole("heading")).toBeNull());
		expect(useStore.getState().uiPrefs.localNetworkNoticeAnswered).toBeUndefined();
	});

	it("shows for a local-terminal-only workspace with zero agents", async () => {
		useStore.setState({
			agents: [],
			layouts: {
				space1: {
					grid: {
						root: {
							type: "branch",
							data: [{ type: "leaf", data: { views: ["t1"] } }],
						},
					},
					panels: {
						t1: {
							id: "t1",
							contentComponent: "terminal",
							params: { binding: { source: "local" } },
						},
					},
				},
			},
		});
		statusMock.mockResolvedValue({ underStarter: true });
		render(<Harness />);

		expect(
			await screen.findByText(t("settings.macosPerms.localNetworkNotice.title")),
		).toBeTruthy();
	});

	it("fires only one backend request on rapid double-click of Continue", async () => {
		statusMock.mockResolvedValue({ underStarter: true });
		let resolveRequest!: (value: { underStarter: boolean; sent: boolean }) => void;
		requestMock.mockImplementationOnce(
			() =>
				new Promise((resolve) => {
					resolveRequest = resolve;
				}),
		);
		render(<Harness />);

		const continueButton = await screen.findByRole("button", {
			name: t("settings.macosPerms.localNetworkNotice.continue"),
		});
		fireEvent.click(continueButton);
		fireEvent.click(continueButton);
		expect(requestMock).toHaveBeenCalledTimes(1);

		await act(async () => resolveRequest({ underStarter: true, sent: true }));
		await waitFor(() => expect(screen.queryByRole("heading")).toBeNull());
	});

	it("waits behind onboarding and open modals in Toaster before showing", async () => {
		statusMock.mockResolvedValue({ underStarter: true });
		useStore.setState({
			uiPrefs: { ...DEFAULT_UI_PREFS, onboardingDismissed: false },
		});
		const closeModal = registerOpenModal();
		try {
			render(<Toaster brief={false} />);
			await waitFor(() => expect(statusMock).toHaveBeenCalledTimes(1));
			expect(
				screen.queryByText(t("settings.macosPerms.localNetworkNotice.title")),
			).toBeNull();

			act(() =>
				useStore.getState().setUiPrefs({ onboardingDismissed: true }),
			);
			// Still held behind the open modal.
			expect(
				screen.queryByText(t("settings.macosPerms.localNetworkNotice.title")),
			).toBeNull();

			act(() => closeModal());
			expect(
				await screen.findByText(
					t("settings.macosPerms.localNetworkNotice.title"),
				),
			).toBeTruthy();
		} finally {
			closeModal();
		}
	});
});
