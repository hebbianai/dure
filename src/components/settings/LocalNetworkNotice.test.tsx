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

const BUILD_A = "11111111-2222-3333-4444-5555555555AA";
const BUILD_B = "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE";

afterEach(() => {
	vi.useRealTimers();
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
		statusMock.mockResolvedValue({ underStarter: true, starterBuild: BUILD_A });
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
		statusMock.mockResolvedValue({ underStarter: true, starterBuild: BUILD_A });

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
		statusMock.mockResolvedValue({ underStarter: false, starterBuild: null });
		render(<Harness />);
		await waitFor(() => expect(statusMock).toHaveBeenCalledTimes(1));
		expect(screen.queryByRole("heading")).toBeNull();
	});

	it("treats Not now as final for this starter build and re-shows once with updated copy when starter build changes", async () => {
		statusMock.mockResolvedValue({ underStarter: true, starterBuild: BUILD_A });
		render(<Harness />);

		fireEvent.click(
			await screen.findByRole("button", {
				name: t("settings.macosPerms.localNetworkNotice.notNow"),
			}),
		);
		expect(useStore.getState().uiPrefs.localNetworkNoticeAnswered).toBe(true);
		expect(useStore.getState().uiPrefs.localNetworkNoticeStarterBuild).toBe(
			BUILD_A,
		);
		expect(screen.queryByRole("heading")).toBeNull();
		cleanup();

		// Same starter build stays hidden across launches.
		statusMock.mockClear();
		statusMock.mockResolvedValue({ underStarter: true, starterBuild: BUILD_A });
		render(<Harness />);
		await waitFor(() => expect(statusMock).toHaveBeenCalledTimes(1));
		expect(screen.queryByRole("heading")).toBeNull();
		cleanup();

		// New starter build shows the notice once more with the re-shown copy.
		statusMock.mockClear();
		statusMock.mockResolvedValue({ underStarter: true, starterBuild: BUILD_B });
		render(<Harness />);
		expect(
			await screen.findByText(
				t("settings.macosPerms.localNetworkNotice.reshownBody"),
			),
		).toBeTruthy();
		fireEvent.click(
			screen.getByRole("button", {
				name: t("settings.macosPerms.localNetworkNotice.notNow"),
			}),
		);
		expect(useStore.getState().uiPrefs.localNetworkNoticeStarterBuild).toBe(
			BUILD_B,
		);
		expect(screen.queryByRole("heading")).toBeNull();
	});

	it("re-shows once with the updated copy for an older answer that recorded no starter build", async () => {
		useStore.setState({
			uiPrefs: {
				...DEFAULT_UI_PREFS,
				onboardingDismissed: true,
				localNetworkNoticeAnswered: true,
			},
		});
		statusMock.mockResolvedValue({ underStarter: true, starterBuild: BUILD_B });
		render(<Harness />);

		expect(
			await screen.findByText(
				t("settings.macosPerms.localNetworkNotice.reshownBody"),
			),
		).toBeTruthy();
		expect(screen.getByRole("button", { name: "Continue" })).toBeTruthy();
		expect(screen.getByRole("button", { name: "Not now" })).toBeTruthy();
	});

	it("shows Checking… while polling every 3 s and closes once two consecutive packets pass", async () => {
		vi.useFakeTimers();
		statusMock.mockResolvedValue({ underStarter: true, starterBuild: BUILD_B });
		const outcomes = [false, true, true];
		let idx = 0;
		requestMock.mockImplementation(async () => ({
			underStarter: true,
			sent: outcomes[idx++] ?? true,
			starterBuild: BUILD_B,
		}));
		render(<Harness />);

		await act(async () => {
			await Promise.resolve();
		});
		const continueButton = screen.getByRole("button", {
			name: t("settings.macosPerms.localNetworkNotice.continue"),
		});
		fireEvent.click(continueButton);

		// First attempt returns sent: false -> button reads Checking… and stays disabled; no System Settings note yet!
		await act(async () => {
			await Promise.resolve();
		});
		expect(requestMock).toHaveBeenCalledTimes(1);
		const checkingButton = screen.getByRole("button", {
			name: t("settings.macosPerms.localNetworkNotice.checking"),
		}) as HTMLButtonElement;
		expect(checkingButton.disabled).toBe(true);
		const notNowButton = screen.getByRole("button", {
			name: t("settings.macosPerms.localNetworkNotice.notNow"),
		}) as HTMLButtonElement;
		expect(notNowButton.disabled).toBe(false);
		expect(
			screen.queryByText(
				t("settings.macosPerms.localNetworkNotice.openSettingsNote"),
			),
		).toBeNull();

		// 3 s: second attempt returns sent: true (1/2) -> still checking.
		await act(async () => {
			await vi.advanceTimersByTimeAsync(3_000);
		});
		expect(requestMock).toHaveBeenCalledTimes(2);
		expect(
			screen.getByRole("button", {
				name: t("settings.macosPerms.localNetworkNotice.checking"),
			}),
		).toBeTruthy();

		// 6 s: third attempt returns sent: true (2/2) -> marks answered with BUILD_B and closes.
		await act(async () => {
			await vi.advanceTimersByTimeAsync(3_000);
		});
		expect(requestMock).toHaveBeenCalledTimes(3);
		expect(useStore.getState().uiPrefs.localNetworkNoticeAnswered).toBe(true);
		expect(useStore.getState().uiPrefs.localNetworkNoticeStarterBuild).toBe(
			BUILD_B,
		);
		expect(screen.queryByRole("heading")).toBeNull();
	});

	it("shows the System Settings recovery note only after 30 s without two consecutive passes", async () => {
		vi.useFakeTimers();
		statusMock.mockResolvedValue({ underStarter: true, starterBuild: BUILD_B });
		requestMock.mockResolvedValue({
			underStarter: true,
			sent: false,
			starterBuild: BUILD_B,
		});
		render(<Harness />);

		await act(async () => {
			await Promise.resolve();
		});
		fireEvent.click(
			screen.getByRole("button", {
				name: t("settings.macosPerms.localNetworkNotice.continue"),
			}),
		);
		await act(async () => {
			await Promise.resolve();
		});
		expect(requestMock).toHaveBeenCalledTimes(1);

		// At 27 s (10 attempts), still checking and System Settings note is NOT shown yet.
		await act(async () => {
			await vi.advanceTimersByTimeAsync(27_000);
		});
		expect(requestMock).toHaveBeenCalledTimes(10);
		expect(
			screen.queryByText(
				t("settings.macosPerms.localNetworkNotice.openSettingsNote"),
			),
		).toBeNull();
		expect(
			screen.getByRole("button", {
				name: t("settings.macosPerms.localNetworkNotice.checking"),
			}),
		).toBeTruthy();

		// At 30 s (11th attempt), shows the recovery note and records the answer.
		await act(async () => {
			await vi.advanceTimersByTimeAsync(3_000);
		});
		expect(requestMock).toHaveBeenCalledTimes(11);
		const note = screen.getByText(
			t("settings.macosPerms.localNetworkNotice.openSettingsNote"),
		);
		expect(note.textContent).toContain("each Dure entry");
		expect(note.textContent).toContain(
			"System Settings → Privacy & Security → Local Network",
		);
		expect(useStore.getState().uiPrefs.localNetworkNoticeAnswered).toBe(true);
		expect(useStore.getState().uiPrefs.localNetworkNoticeStarterBuild).toBe(
			BUILD_B,
		);

		fireEvent.click(
			screen.getByRole("button", { name: t("common.openSettings") }),
		);
		expect(openPrivacyPaneMock).toHaveBeenCalledWith("Privacy_LocalNetwork");

		fireEvent.click(screen.getByRole("button", { name: t("common.close") }));
		expect(screen.queryByRole("heading")).toBeNull();
	});

	it("lets the person dismiss with Not now while Checking… is in progress and stops further probes", async () => {
		vi.useFakeTimers();
		statusMock.mockResolvedValue({ underStarter: true, starterBuild: BUILD_B });
		requestMock.mockResolvedValue({
			underStarter: true,
			sent: false,
			starterBuild: BUILD_B,
		});
		render(<Harness />);

		await act(async () => {
			await Promise.resolve();
		});
		fireEvent.click(
			screen.getByRole("button", {
				name: t("settings.macosPerms.localNetworkNotice.continue"),
			}),
		);
		await act(async () => {
			await Promise.resolve();
		});
		expect(requestMock).toHaveBeenCalledTimes(1);
		const notNowButton = screen.getByRole("button", {
			name: t("settings.macosPerms.localNetworkNotice.notNow"),
		}) as HTMLButtonElement;
		expect(notNowButton.disabled).toBe(false);

		fireEvent.click(notNowButton);
		expect(screen.queryByRole("heading")).toBeNull();
		expect(useStore.getState().uiPrefs.localNetworkNoticeAnswered).toBe(true);
		expect(useStore.getState().uiPrefs.localNetworkNoticeStarterBuild).toBe(
			BUILD_B,
		);

		await act(async () => {
			await vi.advanceTimersByTimeAsync(30_000);
		});
		expect(requestMock).toHaveBeenCalledTimes(1);
	});

	it("keeps the notice retryable without marking answered if the backend request fails", async () => {
		statusMock.mockResolvedValue({ underStarter: true, starterBuild: BUILD_A });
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
		statusMock.mockResolvedValue({ underStarter: true, starterBuild: BUILD_A });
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
		statusMock.mockResolvedValue({ underStarter: true, starterBuild: BUILD_A });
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
		statusMock.mockResolvedValue({ underStarter: true, starterBuild: BUILD_A });
		render(<Harness />);

		expect(
			await screen.findByText(t("settings.macosPerms.localNetworkNotice.title")),
		).toBeTruthy();
	});

	it("fires only one backend request on rapid double-click of Continue", async () => {
		vi.useFakeTimers();
		statusMock.mockResolvedValue({ underStarter: true, starterBuild: BUILD_A });
		let resolveRequest!: (value: {
			underStarter: boolean;
			sent: boolean;
			starterBuild: string;
		}) => void;
		requestMock
			.mockImplementationOnce(
				() =>
					new Promise((resolve) => {
						resolveRequest = resolve;
					}),
			)
			.mockResolvedValueOnce({
				underStarter: true,
				sent: true,
				starterBuild: BUILD_A,
			});
		render(<Harness />);

		await act(async () => {
			await Promise.resolve();
		});
		const continueButton = screen.getByRole("button", {
			name: t("settings.macosPerms.localNetworkNotice.continue"),
		});
		fireEvent.click(continueButton);
		fireEvent.click(continueButton);
		expect(requestMock).toHaveBeenCalledTimes(1);

		await act(async () => {
			resolveRequest({ underStarter: true, sent: true, starterBuild: BUILD_A });
			await Promise.resolve();
		});
		await act(async () => {
			await vi.advanceTimersByTimeAsync(3_000);
		});
		expect(requestMock).toHaveBeenCalledTimes(2);
		expect(screen.queryByRole("heading")).toBeNull();
	});

	it("waits behind onboarding and open modals in Toaster before showing", async () => {
		statusMock.mockResolvedValue({ underStarter: true, starterBuild: BUILD_A });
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
