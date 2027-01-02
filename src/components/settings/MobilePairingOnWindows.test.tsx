// @vitest-environment jsdom
/** Settings → Phone on Windows (#1954). */
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { PairedDevice } from "@/lib/ipc";

const ipc = vi.hoisted(() => ({
	homeDir: vi.fn(),
	hubCodeWithdraw: vi.fn(),
	hubDeviceRevoke: vi.fn(),
	hubDevices: vi.fn(),
	hubHostAct: vi.fn(),
	hubHostState: vi.fn(),
	hubPairingOffer: vi.fn(),
	hubPushService: vi.fn(),
	hubRemovalRetry: vi.fn(),
	hubRemovalStop: vi.fn(),
	hubRemovals: vi.fn(),
	onHubRemovals: vi.fn(),
	onMobilePairingAccess: vi.fn(),
	mobilePairingAccess: vi.fn(),
	mobilePairingNetworks: vi.fn(),
	mobilePairingQr: vi.fn(),
	mobilePairingSupportsHostIds: vi.fn(),
	onHubHostState: vi.fn(),
	hubConnectionOn: vi.fn(),
}));
vi.mock("@/lib/ipc", () => ipc);
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: vi.fn() }));

import { t } from "@/lib/i18n";
import { useStore } from "@/store";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import { MobileConnectivityPage } from "./MobileConnectivityPage";

const server = {
	id: "build",
	name: "Lab",
	host: "build.example",
	user: "dev",
	port: 22,
	auth: "auto" as const,
};
let listed: PairedDevice[];

beforeEach(() => {
	setDesktopPlatform("windows");
	listed = [];
	useStore.setState({ sshHosts: [server] });
	ipc.hubDevices.mockImplementation(async () => [...listed]);
	ipc.hubCodeWithdraw.mockResolvedValue("withdrawn");
	ipc.hubRemovals.mockResolvedValue([]);
	ipc.onHubRemovals.mockResolvedValue(() => {});
	ipc.hubHostState.mockResolvedValue({ route: "backend", notice: null });
	ipc.onHubHostState.mockResolvedValue(() => {});
	ipc.hubConnectionOn.mockResolvedValue(true);
	ipc.hubPushService.mockResolvedValue({ kind: "official" });
	ipc.homeDir.mockResolvedValue("C:\\Users\\dev");
	ipc.mobilePairingNetworks.mockRejectedValue("On Windows, a phone reaches Dure through the relay only");
	ipc.mobilePairingQr.mockResolvedValue({ size: 1, modules: [true] });
	ipc.hubPairingOffer.mockResolvedValue({
		payload: "dure-hub:4?o=a",
		device_id: "phone-1",
		redeemable_for_ms: 300_000,
	});
});

afterEach(() => {
	cleanup();
	useStore.setState({ sshHosts: [] });
	vi.resetAllMocks();
});

const settle = () => act(async () => {});
const text = (id: string) => screen.queryByText(t(id));

it("goes straight to a one-time code, though the person has servers", async () => {
	render(<MobileConnectivityPage />);
	await settle();
	expect(text("settings.mobile.subtitleThroughComputer")).not.toBeNull();
	fireEvent.click(screen.getByRole("button", { name: t("settings.mobile.install.pairCta") }));
	await settle();

	expect(ipc.hubPairingOffer).toHaveBeenCalledWith(expect.any(String), "", "", [], false);
	expect(screen.queryByRole("img", { name: t("settings.mobile.pair.qrAlt") })).not.toBeNull();
	expect(ipc.mobilePairingNetworks).not.toHaveBeenCalled();
	expect(ipc.mobilePairingSupportsHostIds).not.toHaveBeenCalled();
});

it("offers no code while an older backend runs, and names the way out", async () => {
	ipc.hubHostState.mockResolvedValue({ route: "backend", notice: { cause: "backend_unsupported" } });
	render(<MobileConnectivityPage />);
	await settle();
	expect(text("settings.mobile.connection.backendUnsupported")).not.toBeNull();
	expect(screen.queryByRole("button", { name: t("settings.mobile.install.pairCta") })).toBeNull();
	ipc.hubHostAct.mockResolvedValue(undefined);
	fireEvent.click(screen.getByRole("button", { name: t("settings.mobile.connection.useThisAppsBackend") }));
	await settle();
	expect(ipc.hubHostAct.mock.calls[0]?.[0]).toBe("use_this_apps_backend");
	expect(ipc.hubPairingOffer).not.toHaveBeenCalled();
});

it("says why no code could be drawn, and tries again", async () => {
	ipc.hubPairingOffer.mockRejectedValueOnce("This computer couldn't make a one-time code.");
	render(<MobileConnectivityPage />);
	await settle();
	fireEvent.click(screen.getByRole("button", { name: t("settings.mobile.install.pairCta") }));
	await settle();
	expect(text("settings.mobile.pair.failed")).not.toBeNull();
	fireEvent.click(screen.getByRole("button", { name: t("common.viewErrorDetails") }));
	expect(document.body.textContent).toContain("couldn't make a one-time code");

	fireEvent.click(screen.getByRole("button", { name: t("settings.mobile.pair.regenerate") }));
	await settle();
	expect(screen.queryByRole("img", { name: t("settings.mobile.pair.qrAlt") })).not.toBeNull();
});

it("lists a paired phone without asking about keys on servers", async () => {
	listed = [{ device_id: "phone-1", label: "Pixel 11" }];
	render(<MobileConnectivityPage />);
	await settle();
	expect(screen.queryByText("Pixel 11")).not.toBeNull();
	expect(screen.queryByText("Lab")).toBeNull();
	expect(ipc.mobilePairingAccess).not.toHaveBeenCalled();
});
