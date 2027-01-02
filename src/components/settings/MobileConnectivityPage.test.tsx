// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

const {
	homeDir,
	hubCodeWithdraw,
	hubDeviceRevoke,
	hubDevices,
	hubHostAct,
	hubHostState,
	hubPairingOffer,
	hubConnectionOn,
	hubPushService,
	hubRemovals,
	mobilePairingAccess,
	mobilePairingSetAccess,
	onMobilePairingAccess,
	mobilePairingSupportsHostIds,
	mobilePairingNetworks,
	mobilePairingQr,
	onHubHostState,
} = vi.hoisted(() => ({
		hubCodeWithdraw: vi.fn(async (_id: string) => "withdrawn"),
		hubDeviceRevoke: vi.fn(async (_id: string, _label?: string) => true),
		hubRemovals: vi.fn(async () => []),
		hubDevices: vi.fn(async () => [] as PairedDevice[]),
		hubHostAct: vi.fn(async (_action: string) => {}),
		hubHostState: vi.fn(async (): Promise<HubHostState> => ({ route: "backend", notice: null })),
		onHubHostState: vi.fn(async (_callback: (state: HubHostState) => void) => () => {}),
		hubPairingOffer: vi.fn(
			async (_label: string, _address: string, _relay: string, _sshHostIds: string[], _inviteSsh: boolean) => ({
				payload: "dure-hub:4?o=abc",
				device_id: "phone-1",
				redeemable_for_ms: 300_000,
			}),
		),
		mobilePairingAccess: vi.fn(async () => [] as PhoneAccess[] | PhoneAccessList),
		mobilePairingSetAccess: vi.fn<() => Promise<string>>(),
		onMobilePairingAccess: vi.fn(async (_read: (phonesChanged?: boolean) => void) => () => {}),
		mobilePairingSupportsHostIds: vi.fn(async () => true),
		mobilePairingNetworks: vi.fn(async () => [
			{ address: "100.64.1.2", interface: "utun3", tailnet: true },
			{ address: "192.168.0.11", interface: "en0", tailnet: false },
		]),
		mobilePairingQr: vi.fn(async () => ({ size: 1, modules: [true] })),
		hubConnectionOn: vi.fn(async (): Promise<boolean> => true),
		hubPushService: vi.fn(async (): Promise<PushServiceInUse | null> => ({ kind: "official" })),
		homeDir: vi.fn(async () => "/Users/dev"),
	}));
const { writeText } = vi.hoisted(() => ({ writeText: vi.fn(async (_text: string) => {}) }));

vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText }));

vi.mock("@/lib/ipc", () => ({
	homeDir,
	hubCodeWithdraw,
	hubDeviceRevoke,
	hubDevices,
	hubHostAct,
	hubHostState,
	hubPairingOffer,
	hubConnectionOn,
	hubPushService,
	hubRemovals,
	mobilePairingAccess,
	mobilePairingSetAccess,
	onMobilePairingAccess,
	mobilePairingSupportsHostIds,
	mobilePairingNetworks,
	mobilePairingQr,
	onHubHostState,
	onHubRemovals: async () => () => {},
}));

const { schedule } = vi.hoisted(() => ({
	schedule: vi.fn((callback: () => void, delay: number) => setInterval(callback, delay)),
}));
vi.mock("@/lib/scheduling/maintenanceLaneInterval", () => ({
	setMaintenanceLaneInterval: schedule,
	clearMaintenanceLaneInterval: (timer: ReturnType<typeof setInterval>) =>
		clearInterval(timer),
}));

import type { HubHostState } from "@/lib/hub/hostState";
import type { PhoneAccess, PhoneAccessList, PairedDevice, PushServiceInUse } from "@/lib/ipc";
import { t } from "@/lib/i18n";
import { settingsEnglishTranslations as english } from "@/locales/en/settings";
import { useStore } from "@/store";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import { MobileConnectivityPage } from "./MobileConnectivityPage";

/** The phone has now redeemed the code. Run the next scheduled list read. */
async function finishOnPhone() {
	await act(async () => schedule.mock.lastCall?.[0]());
	fireEvent.click(await screen.findByRole("button", { name: t("common.done") }));
	await screen.findByText(t("settings.mobile.devices.title"));
}

afterEach(() => {
	cleanup();
	schedule.mockClear();
	useStore.setState({ sshHosts: [] });
	writeText.mockReset();
	hubCodeWithdraw.mockReset();
	hubDeviceRevoke.mockReset();
	hubPairingOffer.mockReset();
	mobilePairingQr.mockReset();
	mobilePairingSupportsHostIds.mockReset();
	mobilePairingAccess.mockReset();
	mobilePairingSetAccess.mockReset();
	onMobilePairingAccess.mockReset();
	hubDevices.mockReset();
	hubDevices.mockResolvedValue([]);
	hubHostAct.mockReset();
	hubHostState.mockReset();
	hubHostState.mockResolvedValue({ route: "backend", notice: null });
	hubConnectionOn.mockReset();
	hubConnectionOn.mockResolvedValue(true);
	hubPushService.mockReset();
	hubPushService.mockResolvedValue({ kind: "official" });
});

it("says on Windows that no phone can connect yet, and offers no pairing (#1954)", async () => {
	setDesktopPlatform("windows");
	const { container } = render(<MobileConnectivityPage />);
	await vi.waitFor(() => expect(container.textContent).toContain(t("settings.hubRelay.notOnWindows")));
	expect(screen.queryByRole("button", { name: t("settings.mobile.install.pairCta") })).toBeNull();
	expect(screen.queryByText(t("settings.mobile.subtitle"))).toBeNull();
});

describe("Direct server access for a paired phone", () => {
	const hosts = ["build", "studio", "archive"].map((id) => ({
		id, name: id === "archive" ? "Archive" : "Lab", host: `${id}.example`,
		user: "dev", port: 22, auth: "auto" as const,
	}));
	const listed = (enabled: string[]) => [{
		deviceId: "one",
		hosts: hosts.map(({ id }) => ({
			id, installed: enabled.includes(id), unconfirmed: false, unmanaged: false,
		})),
	}];
	const open = (servers = hosts) => {
		useStore.setState({ sshHosts: servers });
		hubDevices.mockResolvedValue([{ device_id: "one", label: "Pixel" }]);
		render(<MobileConnectivityPage />);
	};
	const reply = () => {
		let resolve!: (value: string) => void;
		const promise = new Promise<string>((finish) => { resolve = finish; });
		return { promise, resolve };
	};
	const build = () => screen.findByRole("switch", { name: "Lab dev@build.example" });

	it("reads once, keeps the old switch while removing and retries only that server", async () => {
		mobilePairingAccess.mockResolvedValue(listed(["build"]));
		const pending = reply();
		mobilePairingSetAccess.mockReturnValueOnce(pending.promise);
		open();
		const toggle = await build();
		expect(screen.getByText(t("settings.mobile.pair.servers"))).toBeTruthy();
		expect(toggle.getAttribute("aria-checked")).toBe("true");
		expect(screen.getByRole("switch", { name: "Archive" }).getAttribute("aria-checked")).toBe("false");
		expect(mobilePairingAccess).toHaveBeenCalledTimes(1);
		expect(mobilePairingSetAccess).not.toHaveBeenCalled();
		fireEvent.click(toggle);
		expect(screen.getByText(t("settings.mobile.access.removing"))).toBeTruthy();
		expect(toggle.getAttribute("aria-checked")).toBe("true");
		expect(toggle.getAttribute("aria-disabled")).toBe("true");
		expect((toggle as HTMLButtonElement).disabled).toBe(false);
		fireEvent.click(toggle);
		expect(mobilePairingSetAccess).toHaveBeenCalledTimes(1);
		await act(async () => pending.resolve("unreachable"));
		expect(screen.getByText(t("settings.mobile.access.unreachable"))).toBeTruthy();
		expect(toggle.getAttribute("aria-checked")).toBe("true");
		mobilePairingSetAccess.mockResolvedValueOnce("removed");
		mobilePairingAccess.mockResolvedValue(listed([]));
		fireEvent.click(screen.getByRole("button", { name: t("common.retry") }));
		await waitFor(() => expect(toggle.getAttribute("aria-checked")).toBe("false"));
		expect(mobilePairingSetAccess.mock.calls).toEqual([["one", "build", false], ["one", "build", false]]);
		expect(screen.queryByText(t("settings.mobile.access.unreachable"))).toBeNull();
		expect(hubPairingOffer).not.toHaveBeenCalled();
	});

	it("does not show a grant until confirmed and follows another window", async () => {
		mobilePairingAccess.mockResolvedValue(listed([]));
		const pending = reply();
		mobilePairingSetAccess.mockReturnValueOnce(pending.promise);
		open();
		const toggle = await build();
		fireEvent.click(toggle);
		expect(toggle.getAttribute("aria-checked")).toBe("false");
		expect(screen.getByText(t("settings.mobile.access.adding"))).toBeTruthy();
		mobilePairingAccess.mockResolvedValue(listed(["build"]));
		await act(async () => pending.resolve("added"));
		expect(toggle.getAttribute("aria-checked")).toBe("true");
		expect(mobilePairingSetAccess).toHaveBeenCalledWith("one", "build", true);
		mobilePairingAccess.mockResolvedValue(listed([]));
		await act(async () => onMobilePairingAccess.mock.calls[0][0]());
		expect(toggle.getAttribute("aria-checked")).toBe("false");
	});

	it.each([
		["updateRequired", "settings.mobile.access.updateServer"],
		["unmanaged", "settings.mobile.access.unmanaged"],
	] as const)("keeps access visible after %s", async (result, message) => {
		mobilePairingAccess.mockResolvedValue(listed(["build"]));
		mobilePairingSetAccess.mockResolvedValue(result);
		open();
		fireEvent.click(await build());
		await screen.findByText(t(message));
		const toggle = await build();
		expect(toggle.getAttribute("aria-checked")).toBe("true");
		expect(toggle.getAttribute("aria-disabled")).toBe("true");
		fireEvent.click(toggle);
		expect(mobilePairingSetAccess).toHaveBeenCalledTimes(1);
		fireEvent.click(screen.getByRole("button", { name: t("common.retry") }));
		expect(mobilePairingSetAccess).toHaveBeenCalledTimes(2);
	});

	it.each([
		[true, "settings.mobile.access.earlierRights"],
		[false, "settings.mobile.access.connections"],
	] as const)("says what an open connection keeps after switching to %s", async (enabled, message) => {
		mobilePairingAccess.mockResolvedValue(listed(enabled ? [] : ["build"]));
		mobilePairingSetAccess.mockResolvedValue("connectionsPending");
		open();
		const toggle = await build();
		mobilePairingAccess.mockResolvedValue(listed(enabled ? ["build"] : []));
		fireEvent.click(toggle);
		await screen.findByText(t(message));
		expect(toggle.getAttribute("aria-checked")).toBe(String(enabled));
		// Another window switches it back: the sentence was about this change.
		mobilePairingAccess.mockResolvedValue(listed(enabled ? [] : ["build"]));
		await act(async () => onMobilePairingAccess.mock.calls[0][0]());
		await waitFor(() => expect(screen.queryByText(t(message))).toBeNull());
		expect(screen.queryByText(t("settings.mobile.access.connections"))).toBeNull();
	});

	it("says both that a key was added by hand and what the open connection keeps", async () => {
		mobilePairingAccess.mockResolvedValue(listed([]));
		mobilePairingSetAccess.mockResolvedValue("connectionsPending");
		open();
		const toggle = await build();
		const records = listed(["build"]);
		records[0].hosts[0].unmanaged = true;
		mobilePairingAccess.mockResolvedValue(records);
		fireEvent.click(toggle);
		const said = await screen.findByText(new RegExp(t("settings.mobile.access.earlierRights")));
		expect(said.textContent).toContain(t("settings.mobile.access.unmanaged"));
	});

	it("names a local runtime that needs updating without guessing any switch", async () => {
		mobilePairingAccess.mockRejectedValue("hmux_pairing_update_required");
		open();
		await screen.findByText(t("settings.mobile.pair.updateRuntime"));
		expect(screen.queryByRole("switch")).toBeNull();
	});

	it("drops a failed retry once another window has made that change", async () => {
		mobilePairingAccess.mockResolvedValue(listed(["build"]));
		mobilePairingSetAccess.mockResolvedValue("unreachable");
		open();
		fireEvent.click(await build());
		await screen.findByRole("button", { name: t("common.retry") });
		mobilePairingAccess.mockResolvedValue(listed([]));
		await act(async () => onMobilePairingAccess.mock.calls[0][0]());
		expect((await build()).getAttribute("aria-checked")).toBe("false");
		expect(screen.queryByRole("button", { name: t("common.retry") })).toBeNull();
	});

	it.each([false, true])("offers removal of an uncertain key on reload with last state %s", async (installed) => {
		const records = listed(installed ? ["build"] : []);
		records[0].hosts[0].unconfirmed = true;
		mobilePairingAccess.mockResolvedValue(records);
		open();
		const toggle = await build();
		const row = within(toggle.closest("li")!);
		expect(toggle.getAttribute("aria-checked")).toBe("true");
		expect(row.getByText(t("settings.mobile.access.mayRemain"))).toBeTruthy();
		// Remove already tries a removal again; only an unfinished On needs both.
		expect(row.queryByRole("button", { name: t("common.retry") }) === null).toBe(installed);
		const remove = row.getByRole("button", { name: t("settings.mobile.access.remove") });
		mobilePairingSetAccess.mockResolvedValue("removed");
		mobilePairingAccess.mockResolvedValue(listed([]));
		fireEvent.click(remove);
		await waitFor(() => expect(row.queryByRole("button", { name: t("settings.mobile.access.remove") })).toBeNull());
		expect(mobilePairingSetAccess.mock.calls).toEqual([["one", "build", false]]);
	});

	it("keeps focus on the switch and returns retry focus to it when the retry succeeds", async () => {
		mobilePairingAccess.mockResolvedValue(listed(["build"]));
		const first = reply();
		const second = reply();
		mobilePairingSetAccess.mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
		open();
		const toggle = await build();
		toggle.focus();
		fireEvent.click(toggle);
		expect(document.activeElement).toBe(toggle);
		await act(async () => first.resolve("unreachable"));
		expect(document.activeElement).toBe(toggle);
		const retry = screen.getByRole("button", { name: t("common.retry") });
		retry.focus();
		fireEvent.click(retry);
		expect([toggle, retry]).toContain(document.activeElement);
		mobilePairingAccess.mockResolvedValue(listed([]));
		await act(async () => second.resolve("removed"));
		expect(document.activeElement).toBe(toggle);
	});

	it("shows a personal key notice from the pairing record without moving the switch", async () => {
		const records = listed(["build"]);
		records[0].hosts[0].unmanaged = true;
		mobilePairingAccess.mockResolvedValue(records);
		open();
		expect((await build()).getAttribute("aria-checked")).toBe("true");
		expect(screen.getByText(t("settings.mobile.access.unmanaged"))).toBeTruthy();
	});

	it.each([
		["identityChanged", "settings.mobile.access.identityChanged", true, true, false],
		["notSent", "settings.mobile.access.notSent", false, false, true],
		// The key may be there, so the phone may get in.
		["unreachable", "settings.mobile.access.unconfirmed", false, true, true],
	] as const)("explains %s and shows On whenever the key may be there", async (outcome, message, installed, on, retry) => {
		mobilePairingAccess.mockResolvedValue(listed(installed ? ["build"] : []));
		mobilePairingSetAccess.mockResolvedValue(outcome);
		open();
		const toggle = await build();
		fireEvent.click(toggle);
		await screen.findByText(t(message));
		expect(toggle.getAttribute("aria-checked")).toBe(String(on));
		expect(screen.queryAllByRole("button", { name: t("common.retry") })).toHaveLength(retry ? 1 : 0);
	});

	it("directs the owner of a reinstalled server to pair again", () => {
		expect(english["settings.mobile.access.identityChanged"]).toBe(
			"This server's identity changed. If you reinstalled it, pair this phone again.",
		);
	});

	it("keeps an old Host's advice and other phone lines intact", async () => {
		useStore.setState({ sshHosts: hosts });
		hubDevices.mockResolvedValue([{
			device_id: "one", label: "Pixel", redeemed: { at_ms: 1, connected: true },
			alerts: { state: "off" }, answers_allowed: false,
		}]);
		mobilePairingAccess.mockResolvedValue([]);
		render(<MobileConnectivityPage />);
		await screen.findByText(t("settings.mobile.access.noKey"));
		expect(screen.getByText(t("settings.mobile.devices.alerts.off"))).toBeTruthy();
		expect(screen.getByText(t("settings.mobile.answers.waiting"))).toBeTruthy();
		expect(screen.queryByRole("switch")).toBeNull();
	});

	it("updates the advice when the hub learns of a conflict while Settings is open", async () => {
		useStore.setState({ sshHosts: hosts });
		const phone = { device_id: "one", label: "Pixel", redeemed: { at_ms: 1, connected: false } };
		hubDevices.mockResolvedValue([phone]);
		mobilePairingAccess.mockResolvedValue({ serverKeys: true, devices: [] });
		render(<MobileConnectivityPage />);
		await screen.findByText(t("settings.mobile.access.openPhone"));
		hubDevices.mockResolvedValue([{ ...phone, servers: { refused: true } }]);
		await act(async () => onMobilePairingAccess.mock.calls[0][0](true));
		await screen.findByText(t("settings.mobile.access.keyConflict"));
		expect(screen.queryByText(t("settings.mobile.access.openPhone"))).toBeNull();
	});

	it("asks for an update only after the phone's invitation ended without a key", async () => {
		useStore.setState({ sshHosts: hosts });
		hubDevices.mockResolvedValue([{ device_id: "one", label: "Pixel", redeemed: { at_ms: 1, connected: true } }]);
		mobilePairingAccess.mockResolvedValue({ serverKeys: true, devices: [], inviting: "one" });
		render(<MobileConnectivityPage />);
		await screen.findByText("Pixel");
		await waitFor(() => expect(mobilePairingAccess).toHaveBeenCalled());
		await act(async () => {});
		expect(screen.queryByText(t("settings.mobile.access.updatePhone"))).toBeNull();
		mobilePairingAccess.mockResolvedValue({ serverKeys: true, devices: [] });
		await act(async () => onMobilePairingAccess.mock.lastCall?.[0](false));
		await screen.findByText(t("settings.mobile.access.updatePhone"));
	});

	it("offers another try for a key that isn't recorded yet, and drops the sentence once it is", async () => {
		const [phone] = listed([]);
		mobilePairingAccess.mockResolvedValue({ serverKeys: true, devices: [{ ...phone, keyPending: true }] });
		mobilePairingSetAccess.mockResolvedValue("keyPending");
		open();
		const toggle = await build();
		const row = within(toggle.closest("li")!);
		fireEvent.click(toggle);
		await row.findByText(t("settings.mobile.access.keyPending"));
		fireEvent.click(row.getByRole("button", { name: t("common.retry") }));
		await waitFor(() => expect(mobilePairingSetAccess).toHaveBeenCalledTimes(2));
		await row.findByText(t("settings.mobile.access.keyPending"));
		mobilePairingAccess.mockResolvedValue({ serverKeys: true, devices: [phone] });
		await act(async () => onMobilePairingAccess.mock.lastCall?.[0](false));
		await waitFor(() => expect(row.queryByText(t("settings.mobile.access.keyPending"))).toBeNull());
		mobilePairingSetAccess.mockResolvedValue("added");
		mobilePairingAccess.mockResolvedValue({ serverKeys: true, devices: listed(["build"]) });
		fireEvent.click(toggle);
		await waitFor(() => expect(toggle.getAttribute("aria-checked")).toBe("true"));
		expect(mobilePairingSetAccess.mock.calls).toEqual(Array(3).fill(["one", "build", true]));
	});

	it("keeps the reason for a refused On where this computer can't record the key", async () => {
		mobilePairingAccess.mockResolvedValue({ serverKeys: false, devices: listed([]) });
		mobilePairingSetAccess.mockResolvedValue("keyPending");
		open();
		const toggle = await build();
		fireEvent.click(toggle);
		await within(toggle.closest("li")!).findByText(t("settings.mobile.access.keyPending"));
		await act(async () => onMobilePairingAccess.mock.lastCall?.[0](false));
		expect(within(toggle.closest("li")!).getByText(t("settings.mobile.access.keyPending"))).toBeTruthy();
	});

	it("shows a conflict once above the switches and still permits Off", async () => {
		useStore.setState({ sshHosts: hosts });
		hubDevices.mockResolvedValue([{ device_id: "one", label: "Pixel", servers: { refused: true } }]);
		mobilePairingAccess.mockResolvedValue({ serverKeys: true, devices: listed(["build"]) });
		render(<MobileConnectivityPage />);
		const toggle = await build();
		expect(screen.getAllByText(t("settings.mobile.access.keyConflict"))).toHaveLength(1);
		fireEvent.click(toggle);
		await waitFor(() => expect(mobilePairingSetAccess).toHaveBeenCalledWith("one", "build", false));
	});

	it("shows a background grant and its retry only at its own switch", async () => {
		const records: PhoneAccess[] = listed([]);
		const [buildRow, studio] = records[0].hosts;
		buildRow.grant = "adding";
		studio.grant = "notSent";
		mobilePairingAccess.mockResolvedValue({ serverKeys: true, devices: records });
		open();
		const toggle = await build();
		expect(toggle.getAttribute("aria-busy")).toBe("true");
		expect(within(toggle.closest("li")!).getByText(t("settings.mobile.access.adding"))).toBeTruthy();
		expect(screen.getAllByText(t("settings.mobile.access.notSent"))).toHaveLength(1);
		const failed = screen.getByRole("switch", { name: "Lab dev@studio.example" });
		mobilePairingSetAccess.mockResolvedValueOnce("added");
		mobilePairingAccess.mockResolvedValue(listed(["build", "studio"]));
		fireEvent.click(within(failed.closest("li")!).getByRole("button", { name: t("common.retry") }));
		await waitFor(() => expect(failed.getAttribute("aria-checked")).toBe("true"));
		expect(mobilePairingSetAccess.mock.calls).toEqual([["one", "studio", true]]);
		expect(screen.queryByText(t("settings.mobile.access.notSent"))).toBeNull();
		expect(screen.queryByText(t("settings.mobile.access.adding"))).toBeNull();
	});

	it("does not ask for keys without servers", async () => {
		open([]);
		await screen.findByText("Pixel");
		expect(mobilePairingAccess).not.toHaveBeenCalled();
		expect(screen.queryByRole("switch")).toBeNull();
	});
});

describe("SSH servers for the next phone", () => {
	const hosts = [
		{ id: "abc", name: "Build", host: "build.example" },
		{ id: "def", name: "Full Host", host: "full.example" },
		{ id: "ghi", name: "", host: "archive.example" },
	].map((host) => ({ ...host, port: 22, auth: "auto" as const, user: "dev" }));
	const pair = () => screen.findByRole("button", { name: t("settings.mobile.install.pairCta") });
	const next = () => screen.findByRole("button", { name: t("settings.mobile.pair.continue") });
	const openServers = async () => {
		fireEvent.click(await next());
		return next();
	};
	const code = () => screen.findByRole("img", { name: t("settings.mobile.pair.qrAlt") });
	const box = (name: string) => screen.getByRole("checkbox", { name }) as HTMLInputElement;

	it("requires a separate server step between installation and the first pairing code", async () => {
		useStore.setState({ sshHosts: hosts });
		render(<MobileConnectivityPage />);
		await next();
		expect(screen.queryByRole("button", { name: t("settings.mobile.install.pairCta") })).toBeNull();
		expect(screen.getByText("1/3")).toBeTruthy();
		expect(screen.queryByText(t("settings.mobile.subtitle"))).toBeNull();
		expect(screen.getByText(t("settings.mobile.subtitleWithServers"))).toBeTruthy();
		expect(screen.queryByRole("checkbox")).toBeNull();
		const button = await openServers();
		expect(screen.getByText("2/3")).toBeTruthy();
		expect(screen.getByRole("heading", { name: t("settings.mobile.pair.servers") })).toBeTruthy();
		expect(screen.queryByText(t("settings.mobile.install.heading"))).toBeNull();
		expect(screen.getAllByRole("checkbox")).toHaveLength(3);
		for (const name of ["Build", "Full Host", "archive.example"]) expect(box(name).checked).toBe(true);
		expect(hubPairingOffer).not.toHaveBeenCalled();
		fireEvent.click(button);
		await code();
		expect(screen.getByText("3/3")).toBeTruthy();
		expect(hubPairingOffer.mock.calls[0][1]).toBe("192.168.0.11");
		expect(hubPairingOffer.mock.calls.map((args) => args[3])).toEqual([["abc", "def", "ghi"]]);
	});

	it("goes back to installation without starting an invite and preserves the choice", async () => {
		useStore.setState({ sshHosts: hosts });
		render(<MobileConnectivityPage />);
		await openServers();
		fireEvent.click(box("Build"));
		fireEvent.click(screen.getByRole("button", { name: t("common.back") }));
		expect(screen.getByText(t("settings.mobile.install.heading"))).toBeTruthy();
		await openServers();
		expect(box("Build").checked).toBe(false);
		expect(hubPairingOffer).not.toHaveBeenCalled();
	});

	it("offers all servers from five on and reflects partial selection", async () => {
		const four = [...hosts, { ...hosts[0], id: "4", name: "Studio" }];
		useStore.setState({ sshHosts: four });
		render(<MobileConnectivityPage />);
		const button = await openServers();
		expect(screen.getAllByRole("checkbox")).toHaveLength(4);
		act(() => useStore.setState({ sshHosts: [...four, { ...hosts[0], id: "5", name: "Home" }] }));
		const all = box("모든 서버 (5대)");
		expect(screen.getAllByRole("checkbox")[0]).toBe(all);
		expect(all.checked).toBe(true);
		fireEvent.click(box("Home"));
		expect(all.checked).toBe(false);
		expect(all.indeterminate).toBe(true);
		fireEvent.click(all);
		expect(box("Home").checked).toBe(true);
		expect(all.indeterminate).toBe(false);
		fireEvent.click(all);
		for (const input of screen.getAllByRole("checkbox")) {
			expect((input as HTMLInputElement).checked).toBe(false);
		}
		expect(all.indeterminate).toBe(false);
		expect(screen.getByText(t("settings.mobile.pair.noneSelected"))).toBeTruthy();
		fireEvent.click(button);
		await code();
		expect(hubPairingOffer.mock.calls[0][3]).toEqual([]);
		expect(hubPairingOffer.mock.calls[0][4]).toBe(true);
	});

	it("keeps the server list scrollable without fading names", async () => {
		useStore.setState({ sshHosts: hosts });
		render(<MobileConnectivityPage />);
		await openServers();
		const viewport = screen.getByRole("list").closest('[data-slot="scroll-area-viewport"]');
		expect(viewport).toBeTruthy();
		expect((viewport as HTMLElement).style.maskImage).toBe("");
	});

	it("shows an older runtime before drawing and continues with this computer alone", async () => {
		useStore.setState({ sshHosts: hosts });
		mobilePairingSupportsHostIds.mockResolvedValue(false);
		const onShowUpdates = vi.fn();
		render(<MobileConnectivityPage onShowUpdates={onShowUpdates} />);
		const button = await openServers();
		await screen.findByText(t("settings.mobile.pair.updateRuntime"));
		expect(screen.queryByRole("checkbox")).toBeNull();
		expect(document.activeElement).toBe(screen.getByRole("heading", { name: t("settings.mobile.pair.computerOnly") }));
		expect(screen.queryByRole("button", { name: t("settings.mobile.pair.regenerate") })).toBeNull();
		expect(hubPairingOffer).not.toHaveBeenCalled();
		fireEvent.click(screen.getByRole("button", { name: t("settings.nav.storage") }));
		expect(onShowUpdates).toHaveBeenCalledTimes(1);
		fireEvent.click(button);
		await code();
		expect(hubPairingOffer.mock.calls.map((args) => args[3])).toEqual([[]]);
		expect(hubPairingOffer.mock.calls[0][4]).toBe(true);
		fireEvent.click(screen.getByRole("button", { name: t("common.back") }));
		await screen.findByText(t("settings.mobile.pair.updateRuntime"));
		expect(mobilePairingSupportsHostIds).toHaveBeenCalledTimes(1);
	});

	it("replaces the second phone's list when a pending capability read returns false", async () => {
		useStore.setState({ sshHosts: hosts });
		hubDevices.mockResolvedValue([{ device_id: "existing", label: "Pixel" }]);
		let finish = () => {};
		mobilePairingSupportsHostIds.mockImplementation(() => new Promise((resolve) => {
			finish = () => resolve(false);
		}));
		render(<MobileConnectivityPage />);
		fireEvent.click(await screen.findByRole("button", { name: t("settings.mobile.devices.add") }));
		expect(screen.getByText("1/2")).toBeTruthy();
		fireEvent.click(box("Build"));
		await act(async () => finish());
		expect(screen.queryByRole("checkbox")).toBeNull();
		expect(document.activeElement).toBe(screen.getByRole("heading", { name: t("settings.mobile.pair.computerOnly") }));
		fireEvent.click(await next());
		await code();
		expect(hubPairingOffer.mock.calls[0][3]).toEqual([]);
		expect(mobilePairingSupportsHostIds).toHaveBeenCalledTimes(1);
	});

	it("keeps the choice drawn while a capability read was pending", async () => {
		useStore.setState({ sshHosts: hosts });
		let finish = () => {};
		mobilePairingSupportsHostIds.mockImplementation(() => new Promise((resolve) => {
			finish = () => resolve(false);
		}));
		render(<MobileConnectivityPage />);
		const button = await openServers();
		fireEvent.click(box("Build"));
		fireEvent.click(button);
		await code();
		await act(async () => finish());
		expect(hubPairingOffer.mock.calls.map((args) => args[3])).toEqual([["def", "ghi"]]);
		expect(hubCodeWithdraw).not.toHaveBeenCalled();
		expect(mobilePairingSupportsHostIds).toHaveBeenCalledTimes(1);
	});

	it("leaves the step without starting an invite when the last server disappears", async () => {
		useStore.setState({ sshHosts: hosts });
		render(<MobileConnectivityPage />);
		await openServers();
		act(() => useStore.setState({ sshHosts: [] }));
		expect(screen.queryByText(t("settings.mobile.pair.servers"))).toBeNull();
		expect(screen.getByText("1/2")).toBeTruthy();
		expect(hubPairingOffer).not.toHaveBeenCalled();
	});

	it("keeps the chosen IDs for a new code but resets them for another phone", async () => {
		useStore.setState({ sshHosts: hosts });
		hubDevices.mockResolvedValue([{ device_id: "existing", label: "My phone" }]);
		render(<MobileConnectivityPage />);
		const add = await screen.findByRole("button", { name: t("settings.mobile.devices.add") });
		expect(screen.queryByRole("checkbox")).toBeNull();
		fireEvent.click(add);
		expect(screen.queryByText(t("settings.mobile.install.heading"))).toBeNull();
		expect(screen.getByText("1/2")).toBeTruthy();
		expect(hubPairingOffer).not.toHaveBeenCalled();
		fireEvent.click(box("Build"));
		expect(box("Build").checked).toBe(false);
		fireEvent.click(screen.getByRole("button", { name: t("settings.mobile.pair.continue") }));
		await code();
		expect(hubDeviceRevoke).not.toHaveBeenCalled();
		fireEvent.click(screen.getByRole("button", { name: t("settings.mobile.pair.regenerate") }));
		await waitFor(() =>
			expect(hubPairingOffer.mock.calls.map((args) => args[3])).toEqual([
				["def", "ghi"],
				["def", "ghi"],
			]),
		);
		await code();
		hubDevices.mockResolvedValue([
			{ device_id: "existing", label: "My phone" },
			{ device_id: "phone-1", label: "Second", redeemed: { at_ms: Date.now(), connected: true } },
		]);
		await finishOnPhone();
		await screen.findByText("My phone");
		fireEvent.click(screen.getByRole("button", { name: t("settings.mobile.devices.add") }));
		expect(box("Build").checked).toBe(true);
		fireEvent.click(screen.getByRole("button", { name: t("common.back") }));
		expect(screen.getByText("My phone")).toBeTruthy();
		expect(screen.queryByRole("checkbox")).toBeNull();
	});

	it("can pair with only this computer and never reuses a broader code", async () => {
		useStore.setState({ sshHosts: hosts });
		render(<MobileConnectivityPage />);
		fireEvent.click(await openServers());
		await code();
		fireEvent.click(screen.getByRole("button", { name: t("common.back") }));
		const button = await next();
		for (const input of screen.getAllByRole("checkbox")) fireEvent.click(input);
		fireEvent.click(button);
		await code();
		expect(hubPairingOffer.mock.calls.map((args) => args[3])).toEqual([["abc", "def", "ghi"], []]);
	});

	it("waits for an in-flight broader code before accepting a different choice", async () => {
		useStore.setState({ sshHosts: hosts });
		let finish = () => {};
		hubPairingOffer.mockImplementationOnce(() => new Promise((resolve) => {
			finish = () => resolve({ device_id: "older", payload: "broad", redeemable_for_ms: 300_000 });
		}));
		render(<MobileConnectivityPage />);
		fireEvent.click(await openServers());
		await waitFor(() => expect(hubPairingOffer).toHaveBeenCalledTimes(1));
		fireEvent.click(screen.getByRole("button", { name: t("common.back") }));
		const button = (await next()) as HTMLButtonElement;
		fireEvent.click(box("Build"));
		expect(button.disabled).toBe(true);
		expect(button.getAttribute("aria-busy")).toBe("true");
		expect(screen.getByRole("status").textContent).toContain(t("settings.mobile.qr.building"));
		await act(async () => finish());
		expect(button.disabled).toBe(false);
		expect(hubCodeWithdraw).toHaveBeenCalledWith("older");
		fireEvent.click(button);
		await code();
		expect(hubPairingOffer.mock.calls[1][3]).toEqual(["def", "ghi"]);
		expect(mobilePairingQr).toHaveBeenLastCalledWith("dure-hub:4?o=abc");
		expect(hubDeviceRevoke).not.toHaveBeenCalled();
	});

	it("keeps the add button busy after Back when there is no server step", async () => {
		hubDevices.mockResolvedValue([{ device_id: "existing", label: "Pixel" }]);
		let finish = () => {};
		hubPairingOffer.mockImplementationOnce(() => new Promise((resolve) => {
			finish = () => resolve({ device_id: "late", payload: "late", redeemable_for_ms: 300_000 });
		}));
		render(<MobileConnectivityPage />);
		const add = () => screen.findByRole("button", { name: t("settings.mobile.devices.add") });
		fireEvent.click(await add());
		await waitFor(() => expect(hubPairingOffer).toHaveBeenCalledTimes(1));
		fireEvent.click(screen.getByRole("button", { name: t("common.back") }));
		const button = (await add()) as HTMLButtonElement;
		expect(button.disabled).toBe(true);
		expect(button.getAttribute("aria-busy")).toBe("true");
		await act(async () => finish());
		expect(hubCodeWithdraw).toHaveBeenCalledWith("late");
		expect(button.disabled).toBe(false);
	});

	it("cannot start a replacement with the old selection while its withdrawal is pending", async () => {
		useStore.setState({ sshHosts: hosts });
		let finish = () => {};
		hubCodeWithdraw.mockImplementationOnce(() => new Promise((resolve) => {
			finish = () => resolve("withdrawn");
		}));
		render(<MobileConnectivityPage />);
		fireEvent.click(await openServers());
		await code();
		fireEvent.click(screen.getByRole("button", { name: t("settings.mobile.pair.regenerate") }));
		fireEvent.click(screen.getByRole("button", { name: t("common.back") }));
		fireEvent.click(box("Build"));
		const button = (await next()) as HTMLButtonElement;
		if (!button.disabled) fireEvent.click(button);
		await act(async () => finish());
		if (button.isConnected) fireEvent.click(button);
		await code();
		expect(hubPairingOffer.mock.calls.map((args) => args[3])).toEqual([
			["abc", "def", "ghi"],
			["def", "ghi"],
		]);
		expect(hubCodeWithdraw).toHaveBeenCalledTimes(1);
	});

	it("withdraws the first invite on Back even if drawing its replacement fails", async () => {
		useStore.setState({ sshHosts: hosts });
		render(<MobileConnectivityPage />);
		fireEvent.click(await openServers());
		await code();
		fireEvent.click(screen.getByRole("button", { name: t("common.back") }));
		await next();
		expect(hubCodeWithdraw).toHaveBeenCalledWith("phone-1");
		fireEvent.click(box("Build"));
		hubPairingOffer.mockRejectedValueOnce("hmux_pairing_update_required");
		fireEvent.click(await next());
		await screen.findByText(t("settings.mobile.pair.updateRuntime"));
		expect(hubPairingOffer.mock.calls[1][3]).toEqual(["def", "ghi"]);
		expect(hubCodeWithdraw).toHaveBeenCalledTimes(1);
	});

	it("keeps a redeemed registration when reading its connection status fails", async () => {
		render(<MobileConnectivityPage />);
		fireEvent.click(await pair());
		await code();
		hubCodeWithdraw.mockImplementationOnce(async () => {
			hubDevices.mockRejectedValue(new Error("List unavailable"));
			return "redeemed";
		});
		fireEvent.click(screen.getByRole("button", { name: t("settings.mobile.pair.regenerate") }));
		await screen.findByText(t("settings.mobile.pair.taken"));
		expect(screen.queryByRole("img", { name: t("settings.mobile.pair.qrAlt") })).toBeNull();
		expect(hubDeviceRevoke).not.toHaveBeenCalled();
		expect(hubPairingOffer).toHaveBeenCalledTimes(1);
	});

	it.each(["close", "remove server"])("leaves a known connection to finish SSH pairing on %s", async (action) => {
		useStore.setState({ sshHosts: hosts });
		const page = render(<MobileConnectivityPage />);
		const button = await openServers();
		hubDevices.mockResolvedValue([{ device_id: "phone-1", label: "Pixel", connected: true }]);
		fireEvent.click(button);
		await screen.findByText("Pixel");
		hubCodeWithdraw.mockRejectedValueOnce(new Error("Hub unavailable"));
		if (action === "close") page.unmount();
		else act(() => useStore.setState({ sshHosts: hosts.slice(1) }));
		expect(hubCodeWithdraw).not.toHaveBeenCalled();
		expect(hubDeviceRevoke).not.toHaveBeenCalled();
	});

	it("keeps and shows a phone that connected before replacement", async () => {
		render(<MobileConnectivityPage />);
		fireEvent.click(await pair());
		await code();
		hubCodeWithdraw.mockResolvedValueOnce("redeemed");
		hubDevices.mockResolvedValue([{ device_id: "phone-1", label: "Pixel", connected: true }]);
		fireEvent.click(screen.getByRole("button", { name: t("settings.mobile.pair.regenerate") }));
		await screen.findByText("Pixel");
		expect(hubPairingOffer).toHaveBeenCalledTimes(1);
		expect(hubDeviceRevoke).not.toHaveBeenCalled();
		expect(screen.queryByRole("img", { name: t("settings.mobile.pair.qrAlt") })).toBeNull();
	});

	it("shows a connected phone on return from Back instead of inviting a replacement", async () => {
		render(<MobileConnectivityPage />);
		fireEvent.click(await pair());
		await code();
		hubDevices.mockResolvedValue([{ device_id: "phone-1", label: "Galaxy", connected: true }]);
		hubCodeWithdraw.mockResolvedValueOnce("redeemed");
		fireEvent.click(screen.getByRole("button", { name: t("common.back") }));
		fireEvent.click(await pair());
		await screen.findByText("Galaxy");
		expect(hubDeviceRevoke).not.toHaveBeenCalled();
		expect(hubPairingOffer).toHaveBeenCalledTimes(1);
	});

	it("ends the displayed code when a selected server disappears", async () => {
		useStore.setState({ sshHosts: hosts });
		render(<MobileConnectivityPage />);
		fireEvent.click(await openServers());
		await code();
		act(() => useStore.setState({ sshHosts: hosts.slice(1) }));
		await screen.findByText(t("settings.mobile.pair.serversChanged"));
		expect(screen.queryByRole("img", { name: t("settings.mobile.pair.qrAlt") })).toBeNull();
		expect(hubCodeWithdraw).toHaveBeenCalledWith("phone-1");
		fireEvent.click(screen.getByRole("button", { name: t("common.back") }));
		fireEvent.click(await next());
		await code();
		expect(hubPairingOffer.mock.calls[1][3]).toEqual(["def", "ghi"]);
	});

	it("offers Back for a stale inventory and keeps the command output in details", async () => {
		const detail = "hmux pair did not produce a QR code: error: unknown SSH host ID 'abc'";
		hubPairingOffer.mockRejectedValueOnce(detail);
		useStore.setState({ sshHosts: hosts });
		render(<MobileConnectivityPage />);
		fireEvent.click(await openServers());
		await screen.findByText(t("settings.mobile.pair.serversChanged"));
		expect(screen.queryByText(detail)).toBeNull();
		fireEvent.click(screen.getByRole("button", { name: t("common.viewErrorDetails") }));
		expect(screen.getByText(detail)).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: t("common.back") }));
		await next();
	});

	it("shows a plain sentence for an unexpected pairing error", async () => {
		hubPairingOffer.mockRejectedValueOnce("hmux_exit_2");
		render(<MobileConnectivityPage />);
		fireEvent.click(await pair());
		await screen.findByText(t("settings.mobile.pair.failed"));
		expect(screen.queryByText("hmux_exit_2")).toBeNull();
		fireEvent.click(screen.getByRole("button", { name: t("common.viewErrorDetails") }));
		expect(screen.getByText("hmux_exit_2")).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: t("settings.mobile.pair.regenerate") }));
		await code();
		expect(hubPairingOffer).toHaveBeenCalledTimes(2);
	});

	it("describes direct access separately from sessions reached through this computer", () => {
		expect(english["settings.mobile.pair.servers"]).toBe(
			"Servers your phone connects to directly",
		);
		expect(english["settings.mobile.pair.serversDesc"]).toBe(
			"This works even when this computer is off. Your phone gets its own SSH key on each one.",
		);
		expect(english["settings.mobile.pair.desc"]).toBe(
			"Once paired, your local and SSH sessions open on the phone.",
		);
		expect(english["settings.mobile.pair.updateRuntime"]).toContain(english["settings.nav.storage"]);
	});

	it("distinguishes equal names by account and address", async () => {
		useStore.setState({ sshHosts: hosts.map((host) => ({ ...host, name: "Lab" })) });
		render(<MobileConnectivityPage />);
		await openServers();
		expect(screen.getByRole("img", { name: "dev@full.example" }).className).toContain("text-muted-foreground");
		fireEvent.click(screen.getByRole("checkbox", { name: /Lab.*dev@full.example/ }));
		expect(screen.getByRole("heading", { name: "폰이 직접 연결할 서버" })).toBeTruthy();
		expect(screen.getByText("이 컴퓨터가 꺼져 있어도 연결됩니다. 고른 서버마다 폰의 SSH 키가 등록됩니다.")).toBeTruthy();
		fireEvent.click(await next());
		await code();
		expect(hubPairingOffer.mock.calls[0][3]).toEqual(["abc", "ghi"]);
		expect(screen.getByText("페어링하면 이 컴퓨터의 로컬 세션부터 SSH 세션까지 폰에서 그대로 열립니다.")).toBeTruthy();
	});

	it("omits the list with no servers and sends an explicit empty selection", async () => {
		render(<MobileConnectivityPage />);
		const button = await pair();
		expect(mobilePairingSupportsHostIds).not.toHaveBeenCalled();
		expect(screen.queryByRole("checkbox")).toBeNull();
		expect(screen.queryByText(t("settings.mobile.pair.servers"))).toBeNull();
		fireEvent.click(button);
		await code();
		expect(hubPairingOffer.mock.calls[0][3]).toEqual([]);
	});

	it.each([
		"hmux_pairing_update_required",
		"hmux_independent_install_pairing_capability_unavailable",
	])("opens updates without retrying with every server on runtime update error %s", async (error) => {
		const onShowUpdates = vi.fn();
		useStore.setState({ sshHosts: hosts });
		mobilePairingSupportsHostIds.mockRejectedValue(new Error("No answer"));
		hubPairingOffer.mockRejectedValueOnce(error);
		render(<MobileConnectivityPage onShowUpdates={onShowUpdates} />);
		const button = await openServers();
		fireEvent.click(box("Full Host"));
		fireEvent.click(button);
		await screen.findByText(t("settings.mobile.pair.updateRuntime"));
		expect(screen.getByText("3/3")).toBeTruthy();
		expect(screen.getByRole("heading", { name: t("settings.mobile.pair.heading") })).toBeTruthy();
		expect(screen.queryByRole("button", { name: t("settings.mobile.pair.regenerate") })).toBeNull();
		fireEvent.click(screen.getByRole("button", { name: t("settings.nav.storage") }));
		expect(onShowUpdates).toHaveBeenCalledTimes(1);
		expect(screen.queryByText(t("settings.mobile.qr.building"))).toBeNull();
		expect(hubPairingOffer.mock.calls.map((args) => args[3])).toEqual([["abc", "ghi"]]);
		expect(screen.queryByRole("img", { name: t("settings.mobile.pair.qrAlt") })).toBeNull();
		fireEvent.click(within(screen.getByRole("alert")).getByRole("button", { name: "이 컴퓨터와만 페어링" }));
		await code();
		expect(hubPairingOffer.mock.calls.map((args) => args[3])).toEqual([["abc", "ghi"], []]);
		fireEvent.click(screen.getByRole("button", { name: t("settings.mobile.pair.regenerate") }));
		await waitFor(() => expect(hubPairingOffer.mock.calls[2][3]).toEqual([]));
		expect(mobilePairingSupportsHostIds).toHaveBeenCalledTimes(1);
	});
});

describe("설정 → 모바일", () => {
	it("copies the current offer and leaves pairing only on Done without revoking it", async () => {
		const registered = [{ device_id: "existing-1", label: "Existing phone" }];
		hubDevices.mockImplementation(async () => [...registered]);
		hubPairingOffer.mockResolvedValueOnce({
			device_id: "phone-1",
			payload: "dure-hub:4?o=exact-offer",
			redeemable_for_ms: 300_000,
		});
		render(<MobileConnectivityPage />);
		fireEvent.click(await screen.findByRole("button", { name: /다른 장치와 페어링/ }));
		await screen.findByRole("img", { name: "페어링 QR" });

		fireEvent.click(screen.getByRole("button", { name: "페어링 코드 복사" }));
		await waitFor(() => expect(writeText).toHaveBeenCalledWith("dure-hub:4?o=exact-offer"));
		registered.push({ device_id: "phone-1", label: "New phone" });
		await finishOnPhone();
		expect(await screen.findByText("New phone")).toBeTruthy();
		expect(screen.queryByRole("img", { name: "페어링 QR" })).toBeNull();
		expect(hubDeviceRevoke).not.toHaveBeenCalled();
		expect(hubPairingOffer).toHaveBeenCalledTimes(1);

		hubPairingOffer.mockResolvedValueOnce({ device_id: "phone-2", payload: "next", redeemable_for_ms: 300_000 });
		fireEvent.click(screen.getByRole("button", { name: /다른 장치와 페어링/ }));
		await waitFor(() => expect(hubPairingOffer).toHaveBeenCalledTimes(2));
		expect(hubDeviceRevoke).not.toHaveBeenCalled();
	});

	it("reports a failed pairing-code copy while retaining the QR for retry", async () => {
		writeText.mockRejectedValueOnce(new Error("Clipboard unavailable"));
		render(<MobileConnectivityPage />);
		fireEvent.click(await screen.findByRole("button", { name: /이 컴퓨터와 페어링/ }));
		await screen.findByRole("img", { name: "페어링 QR" });
		fireEvent.click(screen.getByRole("button", { name: "페어링 코드 복사" }));
		expect(await screen.findByRole("alert")).toBeTruthy();
		expect(screen.getByRole("img", { name: "페어링 QR" })).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: "페어링 코드 복사" }));
		await waitFor(() => expect(writeText).toHaveBeenCalledTimes(2));
		await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
	});

	it("takes back the same code again after that failed", async () => {
		hubCodeWithdraw.mockRejectedValueOnce(new Error("The hub did not answer"));
		hubCodeWithdraw.mockResolvedValueOnce("withdrawn");
		render(<MobileConnectivityPage />);
		fireEvent.click(await screen.findByRole("button", { name: /이 컴퓨터와 페어링/ }));
		await screen.findByRole("img", { name: "페어링 QR" });

		fireEvent.click(screen.getByRole("button", { name: /코드 재생성/ }));
		fireEvent.click(await screen.findByRole("button", { name: t("common.viewErrorDetails") }));
		await screen.findByText(/The hub did not answer/);
		expect(hubPairingOffer).toHaveBeenCalledTimes(1);

		fireEvent.click(screen.getByRole("button", { name: /코드 재생성/ }));
		await waitFor(() => expect(hubPairingOffer).toHaveBeenCalledTimes(2));
		expect(hubCodeWithdraw.mock.calls).toEqual([
			["phone-1"],
			["phone-1"],
		]);
	});

	it("keeps the issued QR visible until the user finishes pairing on the phone", async () => {
		const registered: { device_id: string; label: string }[] = [];
		hubDevices.mockImplementation(async () => [...registered]);
		render(<MobileConnectivityPage />);
		fireEvent.click(await screen.findByRole("button", { name: /이 컴퓨터와 페어링/ }));
		await screen.findByRole("img", { name: "페어링 QR" });

		await act(async () => {
			await new Promise((resolve) => setTimeout(resolve, 2100));
		});

		expect(screen.queryByRole("img", { name: "페어링 QR" })).not.toBeNull();
		expect(screen.queryByText("등록된 기기")).toBeNull();
		registered.push({ device_id: "phone-1", label: "내 폰" });
		await finishOnPhone();
		expect(await screen.findByText("내 폰")).toBeTruthy();
		expect(screen.queryByRole("img", { name: "페어링 QR" })).toBeNull();

		hubPairingOffer.mockResolvedValueOnce({ device_id: "phone-2", payload: "next", redeemable_for_ms: 300_000 });
		fireEvent.click(screen.getByRole("button", { name: /다른 장치와 페어링/ }));
		await screen.findByRole("img", { name: "페어링 QR" });
		expect(hubPairingOffer).toHaveBeenCalledTimes(2);
	});

	/** 등록된 폰이 없으면 앱을 받는 단계부터다 (Figma 3326:87446). */
	it("기기가 없으면 1/2 설치 단계를 그린다", async () => {
		render(<MobileConnectivityPage />);

		expect(await screen.findByText("앱을 받고 페어링하세요.")).toBeTruthy();
		expect(screen.getByRole("radio", { name: "iOS" })).toBeTruthy();
		expect(screen.getByRole("radio", { name: "Android" })).toBeTruthy();
	});

	/**
	 * 제안 한 번이 허브 켜기·릴레이 등록까지 끌고 간다 — 화면에 스위치가 없는
	 * 것은 백엔드가 그 일을 하기 때문이지, 빠뜨린 것이 아니다.
	 */
	it("draws once without a network address when there are no servers", async () => {
		render(<MobileConnectivityPage />);
		fireEvent.click(await screen.findByRole("button", { name: /이 컴퓨터와 페어링/ }));

		await waitFor(() => expect(hubPairingOffer).toHaveBeenCalledTimes(1));
		expect(hubPairingOffer.mock.calls[0][1]).toBe("");
		expect(hubPairingOffer.mock.calls[0][3]).toEqual([]);
		expect(hubPairingOffer.mock.calls[0][4]).toBe(false);
		expect(await screen.findByText("휴대폰에서 Dure Mobile을 여세요.")).toBeTruthy();
	});

	/** 등록된 폰이 있으면 마법사가 아니라 목록이다 (Figma 3326:87746). */
	it("등록된 기기가 있으면 목록을 그리고, 등록 해제가 그 기기를 지운다", async () => {
		hubDevices.mockResolvedValue([{ device_id: "phone-1", label: "내 폰" }]);
		render(<MobileConnectivityPage />);

		expect(await screen.findByText("등록된 기기")).toBeTruthy();
		expect(screen.getByText("내 폰")).toBeTruthy();
		// The name stands alone; the id is only what the removal names (#1351).
		expect(screen.queryByText("phone-1")).toBeNull();
		expect(screen.queryByText("앱을 받고 페어링하세요.")).toBeNull();

		fireEvent.click(screen.getByRole("button", { name: "등록 해제" }));
		await waitFor(() =>
			expect(hubDeviceRevoke).toHaveBeenCalledWith("phone-1", "내 폰", []),
		);
	});

	/**
	 * The phone still gets in while the hub has not answered, and after it said
	 * no: the row stays, and the reason is on the page.
	 */
	it("해지가 도는 동안 잠기고, 실패하면 그 사유를 말한다", async () => {
		hubDevices.mockResolvedValue([{ device_id: "phone-1", label: "내 폰" }]);
		let finish: (() => void) | undefined;
		hubDeviceRevoke.mockImplementationOnce(
			() =>
				new Promise((_, reject) => {
					finish = () => reject(new Error("서버의 키를 지우지 못했습니다: build box"));
				}),
		);
		render(<MobileConnectivityPage />);
		fireEvent.click(await screen.findByRole("button", { name: "등록 해제" }));

		const running = await screen.findByRole("button", { name: "해제하는 중…" });
		expect((running as HTMLButtonElement).disabled).toBe(true);

		finish?.();

		fireEvent.click(await screen.findByRole("button", { name: t("common.viewErrorDetails") }));
		expect(
			await screen.findByText(/서버의 키를 지우지 못했습니다: build box/),
		).toBeTruthy();
		// 실패한 기기는 목록에 남는다: 서버가 돌아오면 다시 누를 수 있어야 한다.
		expect(screen.getByText("내 폰")).toBeTruthy();
		expect(screen.getByRole("button", { name: "등록 해제" })).toBeTruthy();
	});

	/** Removing a paired phone from the list asks for no other code. */
	it("registers nothing when the last code's device is removed from the list", async () => {
		const listed = [
			{ device_id: "old-a", label: "A" },
			{ device_id: "old-b", label: "B" },
		];
		hubDevices.mockImplementation(async () => [...listed]);

		hubDeviceRevoke.mockImplementation(async (id?: string) => {
			listed.splice(0, listed.length, ...listed.filter((device) => device.device_id !== id));
			return true;
		});
		const remove = async (label: string) => {
			const row = (await screen.findByText(label)).closest("li") as HTMLElement;
			fireEvent.click(within(row).getByRole("button"));
			await waitFor(() => expect(screen.queryByText(label)).toBeNull());
		};
		render(<MobileConnectivityPage />);
		fireEvent.click(
			await screen.findByRole("button", { name: t("settings.mobile.devices.add") }),
		);
		await screen.findByRole("img", { name: t("settings.mobile.pair.qrAlt") });
		listed.push({ device_id: "phone-1", label: "Code" });
		await finishOnPhone();
		await screen.findByText("Code");

		await remove("A");
		await remove("Code");

		expect(hubPairingOffer).toHaveBeenCalledTimes(1);
		expect(listed).toEqual([{ device_id: "old-b", label: "B" }]);
	});

	it("draws no second code on return while withdrawal remains unanswered", async () => {
		hubCodeWithdraw.mockRejectedValue(new Error("No reply"));
		render(<MobileConnectivityPage />);
		fireEvent.click(await screen.findByRole("button", { name: t("settings.mobile.install.pairCta") }));
		await screen.findByRole("img", { name: t("settings.mobile.pair.qrAlt") });
		fireEvent.click(screen.getByRole("button", { name: t("common.back") }));
		fireEvent.click(await screen.findByRole("button", { name: t("settings.mobile.install.pairCta") }));
		await screen.findByText(t("settings.mobile.pair.failed"));
		expect(hubPairingOffer).toHaveBeenCalledTimes(1);
		expect(screen.queryByRole("img", { name: t("settings.mobile.pair.qrAlt") })).toBeNull();
	});

	it("draws a fresh code after withdrawing the previous one on Back", async () => {
		render(<MobileConnectivityPage />);
		fireEvent.click(await screen.findByRole("button", { name: /이 컴퓨터와 페어링/ }));
		await waitFor(() => expect(hubPairingOffer).toHaveBeenCalledTimes(1));

		fireEvent.click(screen.getByRole("button", { name: /뒤로/ }));
		fireEvent.click(await screen.findByRole("button", { name: /이 컴퓨터와 페어링/ }));

		expect(await screen.findByText("휴대폰에서 Dure Mobile을 여세요.")).toBeTruthy();
		await waitFor(() => expect(hubPairingOffer).toHaveBeenCalledTimes(2));
		expect(hubCodeWithdraw).toHaveBeenCalledWith("phone-1");
	});

	it("withdraws the previous code before drawing its replacement", async () => {
		render(<MobileConnectivityPage />);
		fireEvent.click(await screen.findByRole("button", { name: /이 컴퓨터와 페어링/ }));
		await screen.findByRole("img", { name: "페어링 QR" });

		fireEvent.click(screen.getByRole("button", { name: /코드 재생성/ }));

		await waitFor(() => expect(hubPairingOffer).toHaveBeenCalledTimes(2));
		expect(hubCodeWithdraw).toHaveBeenCalledWith("phone-1");
		expect(hubCodeWithdraw.mock.invocationCallOrder[0]).toBeLessThan(hubPairingOffer.mock.invocationCallOrder[1]);
	});

	/** 목록에서 '다른 장치와 페어링'은 설치 단계를 건너뛰고 코드로 간다. */
	it("다른 장치와 페어링은 곧장 2/2로 간다", async () => {
		hubDevices.mockResolvedValue([{ device_id: "phone-1", label: "내 폰" }]);
		render(<MobileConnectivityPage />);

		fireEvent.click(await screen.findByRole("button", { name: /다른 장치와 페어링/ }));

		expect(await screen.findByText("이 컴퓨터와 페어링")).toBeTruthy();
		await waitFor(() => expect(hubPairingOffer).toHaveBeenCalledTimes(1));
	});
});

describe("Settings → Mobile once the backend hosts the hub", () => {
	const backend: HubHostState = { route: "backend", notice: null };

	it("shows a failed device read instead of the wizard, and reads again on retry", async () => {
		hubHostState.mockResolvedValue(backend);
		hubDevices.mockRejectedValueOnce(new Error("phone_hub_not_hosted"));
		hubDevices.mockRejectedValueOnce(new Error("phone_hub_not_hosted"));
		hubDevices.mockResolvedValue([{ device_id: "phone-1", label: "내 폰" }]);
		render(<MobileConnectivityPage />);

		expect(await screen.findByText("Dure 백엔드에서 폰 목록을 읽지 못했습니다.")).toBeTruthy();
		await waitFor(() => expect(hubDevices).toHaveBeenCalledTimes(2));
		expect(screen.queryByText("앱을 받고 페어링하세요.")).toBeNull();
		// The code stays behind the detail affordance.
		expect(screen.queryByText(/phone_hub_not_hosted/)).toBeNull();
		fireEvent.click(screen.getByRole("button", { name: t("common.viewErrorDetails") }));
		expect(screen.getByText(/phone_hub_not_hosted/)).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: "다시 시도" }));
		expect(await screen.findByText("내 폰")).toBeTruthy();
		expect(screen.queryByText(/phone_hub_not_hosted/)).toBeNull();
	});

	it("says it is getting the connection ready while nothing serves the phones, and reads the list once the backend does", async () => {
		let publish: (state: HubHostState) => void = () => {};
		onHubHostState.mockImplementationOnce(async (callback) => {
			publish = callback;
			return () => {};
		});
		hubHostState.mockResolvedValue({ route: "waiting", notice: null });
		hubDevices.mockRejectedValue(new Error("The phone connection isn't ready yet"));
		render(<MobileConnectivityPage />);
		await waitFor(() => expect(hubDevices).toHaveBeenCalledTimes(1));
		// The read has failed by now.
		await act(async () => {});
		expect(screen.queryByText("앱을 받고 페어링하세요.")).toBeNull();
		expect(screen.queryByText("Dure 백엔드에서 폰 목록을 읽지 못했습니다.")).toBeNull();
		expect(screen.queryByText(/isn't ready yet/)).toBeNull();
		expect(screen.getByText("휴대폰 연결을 준비하고 있습니다…")).toBeTruthy();
		hubDevices.mockResolvedValue([{ device_id: "phone-1", label: "내 폰" }]);
		act(() => publish(backend));
		expect(await screen.findByText("내 폰")).toBeTruthy();
		expect(screen.queryByText("휴대폰 연결을 준비하고 있습니다…")).toBeNull();
	});

	it.each([
		{
			notice: { cause: "copied" },
			sentence: "이 Dure 폴더가 복사되었거나 복원되어 이 컴퓨터의 폰 연결이 꺼져 있습니다.",
			action: "여기서 켜기",
			confirm: "폰은 한 번에 한 컴퓨터에만 연결됩니다.",
			sent: "turn_on_here",
		},
		{
			notice: { cause: "broken", reason: "hub-autostart.json is not a record this host reads" },
			sentence: "이 컴퓨터의 폰 연결이 꺼져 있습니다: 저장된 설정을 읽을 수 없습니다.",
			action: "처음부터 다시",
			confirm: "모든 폰을 다시 페어링해야 합니다.",
			sent: "start_over",
		},
		{
			notice: { cause: "backend_unsupported" },
			sentence: "실행 중인 Dure 백엔드가 지원하지 않아 이 컴퓨터의 폰 연결이 꺼져 있습니다.",
			action: "이 앱의 백엔드 사용",
			confirm: undefined,
			sent: "use_this_apps_backend",
		},
	] as const)("shows only the $notice.cause notice and runs its one action", async (row) => {
		hubHostState.mockResolvedValue({ route: "backend", notice: row.notice });
		hubDevices.mockResolvedValue([{ device_id: "phone-1", label: "내 폰" }]);
		render(<MobileConnectivityPage />);

		expect(await screen.findByText(row.sentence)).toBeTruthy();
		await waitFor(() => expect(hubDevices).toHaveBeenCalled());
		expect(screen.queryByText("내 폰")).toBeNull();
		expect(screen.queryByText("앱을 받고 페어링하세요.")).toBeNull();
		expect(screen.queryByRole("button", { name: /다른 장치와 페어링/ })).toBeNull();
		const reason = "reason" in row.notice ? row.notice.reason : undefined;
		if (reason !== undefined) {
			expect(screen.queryByText(reason)).toBeNull();
			fireEvent.click(screen.getByRole("button", { name: t("common.viewErrorDetails") }));
			expect(screen.getByText(reason)).toBeTruthy();
		} else {
			expect(screen.queryByRole("button", { name: t("common.viewErrorDetails") })).toBeNull();
		}

		fireEvent.click(screen.getByRole("button", { name: row.action }));
		if (row.confirm) {
			expect(await screen.findByText(row.confirm, { exact: false })).toBeTruthy();
			expect(hubHostAct).not.toHaveBeenCalled();
			const dialog = screen.getByRole("dialog");
			fireEvent.click(within(dialog).getByRole("button", { name: row.action }));
		}
		await waitFor(() => expect(hubHostAct).toHaveBeenCalledWith(row.sent));
	});

	it("shows only a failed handover's notice, with the phones off, and retries it", async () => {
		hubHostState.mockResolvedValue({
			route: "waiting",
			notice: { cause: "handover_failed", reason: "백엔드가 답하지 않았습니다" },
		});
		hubDevices.mockResolvedValue([{ device_id: "phone-1", label: "내 폰" }]);
		render(<MobileConnectivityPage />);

		expect(
			await screen.findByText(
				"이 컴퓨터에서 휴대폰 연결이 꺼져 있습니다: 연결을 옮기는 작업이 끝나지 않았습니다.",
			),
		).toBeTruthy();
		expect(screen.queryByText("내 폰")).toBeNull();
		expect(screen.queryByText("앱을 받고 페어링하세요.")).toBeNull();
		expect(screen.queryByText("휴대폰 연결을 준비하고 있습니다…")).toBeNull();
		fireEvent.click(screen.getByRole("button", { name: "다시 시도" }));
		await waitFor(() => expect(hubHostAct).toHaveBeenCalledWith("try_again"));
	});

	it.each([
		{
			notice: {
				cause: "lock_failed",
				file: "/Users/dev/.dure/phone-hub.lock",
				reason: "Permission denied (os error 13)",
			},
			sentence: () =>
				t("settings.mobile.connection.lockFailed", { file: "~/.dure/phone-hub.lock" }),
		},
		{
			notice: { cause: "mutes_unreadable", reason: "no such table" },
			sentence: () => t("settings.mobile.connection.mutesUnreadable"),
		},
	] as const)("says that $notice.cause keeps phones out, and lists them once it ends", async (row) => {
		let publish: (state: HubHostState) => void = () => {};
		onHubHostState.mockImplementationOnce(async (callback) => {
			publish = callback;
			return () => {};
		});
		hubHostState.mockResolvedValue({ route: "backend", notice: row.notice });
		hubDevices.mockRejectedValue(new Error("phone_hub_not_hosted"));
		render(<MobileConnectivityPage />);

		expect(await screen.findByText(row.sentence())).toBeTruthy();
		// Nothing to press but the details.
		expect(screen.queryByRole("button", { name: t("common.retry") })).toBeNull();
		expect(screen.queryByText(row.notice.reason)).toBeNull();
		fireEvent.click(screen.getByRole("button", { name: t("common.viewErrorDetails") }));
		expect(screen.getByText(row.notice.reason)).toBeTruthy();

		hubDevices.mockResolvedValue([{ device_id: "phone-1", label: "내 폰" }]);
		act(() => publish(backend));
		expect(await screen.findByText("내 폰")).toBeTruthy();
		expect(screen.queryByText(row.sentence())).toBeNull();
	});

	it("says why an action failed and keeps its button", async () => {
		hubHostState.mockResolvedValue({ route: "backend", notice: { cause: "backend_unsupported" } });
		hubHostAct.mockRejectedValueOnce(new Error("backend_reconcile_cli_unavailable"));
		render(<MobileConnectivityPage />);

		fireEvent.click(await screen.findByRole("button", { name: "이 앱의 백엔드 사용" }));
		expect(await screen.findByText("실행하지 못했습니다.")).toBeTruthy();
		expect(screen.queryByText(/backend_reconcile_cli_unavailable/)).toBeNull();
		fireEvent.click(screen.getByRole("button", { name: t("common.viewErrorDetails") }));
		expect(screen.getByText(/backend_reconcile_cli_unavailable/)).toBeTruthy();
		expect(screen.getByRole("button", { name: "이 앱의 백엔드 사용" })).toBeTruthy();
	});
});

describe("Settings → Mobile: whether phones can connect", () => {
	const off = t("settings.mobile.connectionOff");

	it("says quietly that the connection is off while no phone is paired", async () => {
		hubConnectionOn.mockResolvedValue(false);
		render(<MobileConnectivityPage />);
		const line = await screen.findByText(off);
		expect(line.className).toContain("text-muted-foreground");
		expect(line.querySelector("svg")).toBeNull();
	});

	it("follows the connection itself, which outlives the last phone by a moment", async () => {
		vi.useFakeTimers({ shouldAdvanceTime: true });
		try {
			render(<MobileConnectivityPage />);
			await waitFor(() => expect(hubConnectionOn).toHaveBeenCalled());
			expect(screen.queryByText(off)).toBeNull();
			hubConnectionOn.mockResolvedValue(false);
			await act(() => vi.advanceTimersByTimeAsync(5_000));
			expect(screen.getByText(off)).toBeTruthy();
			hubConnectionOn.mockResolvedValue(true);
			await act(() => vi.advanceTimersByTimeAsync(5_000));
			expect(screen.queryByText(off)).toBeNull();
		} finally {
			vi.useRealTimers();
		}
	});

	it("makes way for a pairing code on screen", async () => {
		hubConnectionOn.mockResolvedValue(false);
		render(<MobileConnectivityPage />);
		await screen.findByText(off);
		fireEvent.click(await screen.findByRole("button", { name: t("settings.mobile.install.pairCta") }));
		await screen.findByRole("img", { name: t("settings.mobile.pair.qrAlt") });
		expect(screen.queryByText(off)).toBeNull();
	});

	it("says nothing with a phone paired, or where the answer or the list is missing", async () => {
		hubConnectionOn.mockResolvedValue(false);
		hubDevices.mockResolvedValue([{ device_id: "phone-1", label: "내 폰" }]);
		render(<MobileConnectivityPage />);
		expect(await screen.findByText("내 폰")).toBeTruthy();
		expect(hubConnectionOn).not.toHaveBeenCalled();
		cleanup();

		hubDevices.mockRejectedValue(new Error("unreadable"));
		render(<MobileConnectivityPage />);
		expect(await screen.findByText(t("settings.mobile.devices.readFailed"))).toBeTruthy();
		expect(hubConnectionOn).not.toHaveBeenCalled();
		cleanup();

		hubDevices.mockResolvedValue([]);
		hubConnectionOn.mockRejectedValue(new Error("no answer"));
		render(<MobileConnectivityPage />);
		await waitFor(() => expect(hubConnectionOn).toHaveBeenCalled());
		expect(screen.queryByText(off)).toBeNull();
	});
});

describe("Settings → Mobile: where phone alerts go", () => {
	const custom = t("settings.mobile.pushService.custom", { origin: "https://push.example.org" });
	const unusable = t("settings.mobile.pushService.unusable", {
		file: "~/.dure/hub-push-service.json",
	});
	const brokenFile = {
		kind: "unusable",
		file: "/Users/dev/.dure/hub-push-service.json",
	} as const;

	it("says nothing of the official service, or when the host doesn't say", async () => {
		for (const inUse of [{ kind: "official" } as const, null]) {
			hubPushService.mockResolvedValue(inUse);
			hubDevices.mockResolvedValue([{ device_id: "phone-1", label: "내 폰" }]);
			render(<MobileConnectivityPage />);
			expect(await screen.findByText("내 폰")).toBeTruthy();
			await waitFor(() => expect(hubPushService).toHaveBeenCalled());
			expect(screen.queryByText(custom)).toBeNull();
			expect(screen.queryByText(unusable)).toBeNull();
			cleanup();
			hubPushService.mockClear();
		}
	});

	it("names a custom service by its origin, as a quiet line under the description", async () => {
		hubPushService.mockResolvedValue({ kind: "custom", origin: "https://push.example.org" });
		render(<MobileConnectivityPage />);
		const line = await screen.findByText(custom);
		expect(custom).toContain("https://push.example.org");
		expect(line.className).toContain("text-muted-foreground");
		expect(line.querySelector("svg")).toBeNull();
		// In the title block, right under the description: no card of its own.
		expect(line.previousElementSibling?.textContent).toBe(t("settings.mobile.subtitle"));
	});

	it("names a file that can't be used from home, with the way out, once the backend's hub serves", async () => {
		let publish: (state: HubHostState) => void = () => {};
		onHubHostState.mockImplementationOnce(async (callback) => {
			publish = callback;
			return () => {};
		});
		hubHostState.mockResolvedValue({ route: "waiting", notice: null });
		hubPushService.mockRejectedValue(new Error("The phone connection isn't ready yet"));
		render(<MobileConnectivityPage />);
		await waitFor(() => expect(hubPushService).toHaveBeenCalledTimes(1));
		hubPushService.mockResolvedValue(brokenFile);
		act(() => publish({ route: "backend", notice: null }));
		const line = await screen.findByText(unusable);
		expect(line.className).toContain("text-status-warn");
		expect(line.querySelector("svg")).not.toBeNull();
		expect(hubPushService).toHaveBeenCalledTimes(2);
	});

	it("keeps the path whole when the home can't be read", async () => {
		homeDir.mockRejectedValueOnce(new Error("no home"));
		hubPushService.mockResolvedValue(brokenFile);
		render(<MobileConnectivityPage />);
		expect(
			await screen.findByText(
				t("settings.mobile.pushService.unusable", { file: brokenFile.file }),
			),
		).toBeTruthy();
	});

	it("leaves the line out while one notice stands in for the page", async () => {
		hubHostState.mockResolvedValue({ route: "backend", notice: { cause: "backend_unsupported" } });
		hubPushService.mockResolvedValue(brokenFile);
		render(<MobileConnectivityPage />);
		expect(await screen.findByRole("button", { name: "이 앱의 백엔드 사용" })).toBeTruthy();
		expect(screen.queryByText(unusable)).toBeNull();
	});
});

describe("Settings → Mobile: each phone's alerts", () => {
	it("says whether alerts reach each phone, and what to do on one they do not", async () => {
		hubDevices.mockResolvedValue([
			{
				device_id: "phone-1",
				label: "Registered",
				alerts: {
					state: "on",
					preference: "approvals",
					renews_by: Math.floor(Date.now() / 1000) + 24 * 60 * 60,
				},
			},
			{ device_id: "phone-2", label: "Paused", alerts: { state: "paused" } },
			{ device_id: "phone-3", label: "Older", alerts: { state: "update_phone" } },
			{ device_id: "phone-4", label: "Off", alerts: { state: "off" } },
			{ device_id: "phone-5", label: "Older computer" },
		]);
		render(<MobileConnectivityPage />);
		expect(await screen.findByText("Registered")).toBeTruthy();
		const row = (label: string) => screen.getByText(label).closest("li") as HTMLElement;
		const on = within(row("Registered")).getByText((text) =>
			text.startsWith(`${t("settings.mobile.devices.alerts.approvals")} · `),
		);
		expect(on.className).toContain("text-muted-foreground");
		const paused = within(row("Paused")).getByText(t("settings.mobile.devices.alerts.paused"));
		expect(paused.className).toContain("text-status-warn");
		expect(
			within(row("Older")).getByText(t("settings.mobile.devices.alerts.updatePhone")),
		).toBeTruthy();
		const off = within(row("Off")).getByText(t("settings.mobile.devices.alerts.off"));
		expect(off.className).toContain("text-muted-foreground");
		// A computer that does not say: no line at all.
		expect(row("Older computer").querySelectorAll("span.text-xs")).toHaveLength(0);
	});
});
