// @vitest-environment jsdom
/** Settings → Phone with one-time codes (#1407). */
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PairedDevice } from "@/lib/ipc";

const LIFETIME_MS = 300_000;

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
	mobilePairingNetworks: vi.fn(),
	mobilePairingQr: vi.fn(),
	onHubHostState: vi.fn(),
	hubConnectionOn: vi.fn(),
}));
vi.mock("@/lib/ipc", () => ipc);
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: vi.fn() }));
vi.mock("@/lib/scheduling/maintenanceLaneInterval", () => ({
	setMaintenanceLaneInterval: (callback: () => void, delay: number) =>
		setInterval(callback, delay),
	clearMaintenanceLaneInterval: (timer: ReturnType<typeof setInterval>) =>
		clearInterval(timer),
}));

import { t } from "@/lib/i18n";
import { durableAppStorage, useStore } from "@/store";
import { MobileConnectivityPage } from "./MobileConnectivityPage";

/** What the hub has on its list. */
let listed: PairedDevice[];
/** The codes drawn so far, each for a device of its own. */
let drawn: number;
/** Whether the hub can draw one-time codes. */
let drawsOneTime: boolean;

beforeEach(() => {
	vi.useFakeTimers({ now: 1_800_000_000_000 });
	listed = [];
	drawn = 0;
	drawsOneTime = true;
	ipc.hubDevices.mockImplementation(async () => [...listed]);
	ipc.hubDeviceRevoke.mockImplementation(async (id: string) => {
		const removed = listed.some((device) => device.device_id === id);
		listed = listed.filter((device) => device.device_id !== id);
		return removed;
	});
	ipc.hubRemovals.mockResolvedValue([]);
	ipc.onHubRemovals.mockResolvedValue(() => {});
	ipc.hubCodeWithdraw.mockImplementation(async (id: string) => {
		listed = listed.filter((device) => device.device_id !== id || device.redeemed || device.connected);
		return listed.some((device) => device.device_id === id) ? "redeemed" : "withdrawn";
	});
	ipc.hubHostState.mockResolvedValue({ route: "backend", notice: null });
	ipc.onHubHostState.mockResolvedValue(() => {});
	ipc.hubConnectionOn.mockResolvedValue(true);
	ipc.hubPushService.mockResolvedValue({ kind: "official" });
	ipc.homeDir.mockResolvedValue("/Users/dev");
	ipc.mobilePairingNetworks.mockResolvedValue([
		{ address: "192.168.0.11", interface: "en0", tailnet: false },
	]);
	ipc.mobilePairingQr.mockResolvedValue({ size: 1, modules: [true] });
	ipc.hubPairingOffer.mockImplementation(
		async (label: string, _address: string, _relay: string, oneTime: boolean) => {
			drawn += 1;
			const device_id = `phone-${drawn}`;
			if (oneTime && drawsOneTime) {
				return { payload: "dure-hub:4?o=a", device_id, redeemable_for_ms: LIFETIME_MS };
			}
			listed.push({ device_id, label });
			return { payload: "dure-hub:3?o=a", device_id, redeemable_for_ms: null };
		},
	);
});

afterEach(() => {
	cleanup();
	vi.restoreAllMocks();
	vi.useRealTimers();
	vi.resetAllMocks();
});

const pass = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
const button = (id: string) =>
	screen.queryByRole("button", { name: t(id) }) as HTMLButtonElement | null;
const press = async (id: string) => {
	fireEvent.click(button(id) as HTMLButtonElement);
	await pass(0);
};
/** A button of the row for a code that was taken back here. */
const pressOnCode = async (id: string) => {
	const name = `${t(id)}: ${t("settings.mobile.removals.code.name")}`;
	fireEvent.click(screen.getByRole("button", { name }));
	await pass(0);
};
const qr = () => screen.queryByRole("img", { name: t("settings.mobile.pair.qrAlt") });

/** A phone redeems the code on screen. */
const redeem = (connected: boolean) => {
	listed = [
		...listed.filter((device) => device.device_id !== `phone-${drawn}`),
		{
			device_id: `phone-${drawn}`,
			label: "Pixel 11",
			redeemed: { at_ms: Date.now(), connected },
		},
	];
};

async function openPairing() {
	const page = render(<MobileConnectivityPage />);
	await pass(0);
	await press("settings.mobile.install.pairCta");
	return page;
}

describe("a one-time pairing code", () => {
	it.each(["empty", "failed"])("needs no invitation without SSH servers (network read: %s)", async (read) => {
		if (read === "failed") ipc.mobilePairingNetworks.mockRejectedValueOnce("No interfaces");
		else ipc.mobilePairingNetworks.mockResolvedValue([]);
		await openPairing();
		expect(ipc.hubPairingOffer).toHaveBeenCalledWith(expect.any(String), "", "", true, [], false);
		expect(qr()).not.toBeNull();
	});

	it("keeps the invitation until the server list has loaded", async () => {
		vi.spyOn(useStore.persist, "hasHydrated").mockReturnValue(false);
		await openPairing();
		expect(ipc.hubPairingOffer.mock.calls[0][5]).toBe(true);
	});

	it("keeps the invitation when the saved server list could not be read", async () => {
		vi.spyOn(durableAppStorage, "hydrationReadable").mockReturnValue(false);
		await openPairing();
		expect(ipc.hubPairingOffer.mock.calls[0][5]).toBe(true);
	});

	it("says what it needs and is finished by a phone, not by the person", async () => {
		await openPairing();
		expect(ipc.hubPairingOffer.mock.calls[0][3]).toBe(true);
		expect(qr()).not.toBeNull();
		expect(screen.getByText(/0\.1\.10/)).toBeTruthy();
		expect(screen.getByText(t("settings.mobile.pair.oneTime", { minutes: 5 }))).toBeTruthy();
		expect(button("common.done")).toBeNull();
		expect(screen.getByRole("status").textContent).toContain(
			t("settings.mobile.pair.waitingForPhone"),
		);

		await pass(10_000);
		expect(qr()).not.toBeNull();
		expect(button("common.done")).toBeNull();
		expect(screen.getByRole("status").textContent).toContain(
			t("settings.mobile.pair.waitingForPhone"),
		);
	});

	it("shows who redeemed it, and then that the phone connected", async () => {
		await openPairing();
		redeem(false);
		await pass(2000);

		const age = t("common.time.justNow");
		expect(screen.getByRole("status").textContent).toContain("Pixel 11");
		expect(screen.queryByText(t("settings.mobile.pair.waitingForPhone"))).toBeNull();
		expect(screen.getByText(t("settings.mobile.pair.waiting", { age }))).toBeTruthy();
		expect(qr()).toBeNull();
		expect(button("common.back")).toBeNull();
		// It would remove the phone that has just paired.
		expect(button("settings.mobile.pair.olderApp")).toBeNull();
		expect(button("common.done")?.disabled).toBe(false);

		redeem(true);
		await pass(2000);
		expect(screen.getByText(t("settings.mobile.devices.paired", { age }))).toBeTruthy();

		// Nothing about it can change any more.
		const reads = ipc.hubDevices.mock.calls.length;
		await pass(20_000);
		expect(ipc.hubDevices.mock.calls.length).toBe(reads);

		await press("common.done");
		expect(screen.getByText(t("settings.mobile.devices.title"))).toBeTruthy();
		expect(screen.getByText("Pixel 11")).toBeTruthy();
		expect(ipc.hubDeviceRevoke).not.toHaveBeenCalled();
	});

	it.each([
		{ connected: false, link: "settings.mobile.pair.removeAndRetry" },
		{ connected: true, link: "settings.mobile.pair.notYours" },
	])(
		"removes the phone that used it and draws another code (connected: $connected)",
		async ({ connected, link }) => {
			await openPairing();
			redeem(connected);
			await pass(2000);

			await press(link);

			expect(ipc.hubDeviceRevoke.mock.calls).toEqual([["phone-1", "Pixel 11", []]]);
			expect(listed).toEqual([]);
			expect(ipc.hubPairingOffer).toHaveBeenCalledTimes(2);
			expect(qr()).not.toBeNull();
		},
	);

	/** The phone used it a moment before the click, and the page had not read
	 *  the list since. */
	it("never removes a phone that used it when the person asks for a new code", async () => {
		await openPairing();
		redeem(true);
		await press("settings.mobile.pair.regenerate");

		expect(ipc.hubCodeWithdraw.mock.calls).toEqual([["phone-1", true]]);
		expect(ipc.hubDeviceRevoke).not.toHaveBeenCalled();
		expect(ipc.hubPairingOffer).toHaveBeenCalledTimes(1);
		await pass(2000);
		expect(screen.getByRole("status").textContent).toContain("Pixel 11");
		expect(listed).toHaveLength(1);
	});

	/** It gets in no more, so nobody waits for its servers. */
	it("shows a new code at once although a server may still let that phone in", async () => {
		await openPairing();
		redeem(false);
		await pass(2000);
		const left = [{ name: "build box", failure: "Offline", gone: false }];
		ipc.hubRemovals.mockResolvedValue([
			{ deviceId: "phone-1", label: "Pixel 11", cut: true, left, unsure: null, saved: true },
		]);
		await press("settings.mobile.pair.removeAndRetry");
		expect(listed).toEqual([]);
		expect(ipc.hubPairingOffer).toHaveBeenCalledTimes(2);
		expect(qr()).not.toBeNull();
		expect(screen.getByRole("alert").textContent).toContain("build box");
	});

	it("stops looking for a phone that used it and stayed quiet", async () => {
		await openPairing();
		redeem(false);
		await pass(11 * 60_000);
		const reads = ipc.hubDevices.mock.calls.length;
		await pass(60_000);
		expect(ipc.hubDevices.mock.calls.length).toBe(reads);
		expect(screen.getByRole("status").textContent).toContain("Pixel 11");
	});

	it("offers a new code once its time is up", async () => {
		await openPairing();
		await pass(LIFETIME_MS + 2000);
		expect(qr()).toBeNull();
		expect(screen.getByText(t("settings.mobile.pair.expired"))).toBeTruthy();
		expect(screen.queryByText(t("settings.mobile.pair.waitingForPhone"))).toBeNull();

		await press("settings.mobile.pair.regenerate");
		expect(qr()).not.toBeNull();
		expect(ipc.hubPairingOffer).toHaveBeenCalledTimes(2);
	});

	/** Whoever saw the code could still use it, or only its SSH invite. */
	it("takes an unused code back when the dialog closes", async () => {
		const page = await openPairing();
		page.unmount();
		expect(ipc.hubCodeWithdraw.mock.calls).toEqual([["phone-1", true]]);
		expect(ipc.hubDeviceRevoke).not.toHaveBeenCalled();
	});

	it("takes an unused code back on the way to the first step, and draws another", async () => {
		await openPairing();
		await press("common.back");
		expect(ipc.hubCodeWithdraw.mock.calls).toEqual([["phone-1", true]]);

		await press("settings.mobile.install.pairCta");
		expect(ipc.hubPairingOffer).toHaveBeenCalledTimes(2);
		expect(qr()).not.toBeNull();
		expect(ipc.hubCodeWithdraw).toHaveBeenCalledTimes(1);
	});

	it("takes nothing back once the person is done", async () => {
		await openPairing();
		redeem(true);
		await pass(2000);
		await press("common.done");
		expect(ipc.hubCodeWithdraw).not.toHaveBeenCalled();
	});

	/** The phone redeemed it a moment before the person went back, and the page
	 *  had not read the list since. */
	it("keeps the phone that used it when the person goes back", async () => {
		await openPairing();
		redeem(true);
		await press("common.back");
		await press("settings.mobile.install.pairCta");
		await pass(2000);

		expect(screen.getByRole("status").textContent).toContain("Pixel 11");
		expect(ipc.hubPairingOffer).toHaveBeenCalledTimes(1);
		expect(ipc.hubDeviceRevoke).not.toHaveBeenCalled();
	});

	/** Back on the step before the hub has answered for the code left. */
	it("shows the phone that used it when the person comes straight back", async () => {
		await openPairing();
		redeem(true);
		let answer = (_: unknown) => {};
		ipc.hubCodeWithdraw.mockImplementationOnce(
			() =>
				new Promise((done) => {
					answer = done;
				}),
		);
		await press("common.back");
		await press("settings.mobile.install.pairCta");
		answer("redeemed");
		await pass(2000);

		expect(screen.getByRole("status").textContent).toContain("Pixel 11");
		expect(ipc.hubPairingOffer).toHaveBeenCalledTimes(1);
	});

	it("shows the phone that used it when the person left while asking for a new code", async () => {
		await openPairing();
		redeem(true);
		const answers: (() => void)[] = [];
		ipc.hubCodeWithdraw.mockImplementation(
			() =>
				new Promise((answer) => {
					answers.push(() => answer("redeemed"));
				}),
		);
		await press("settings.mobile.pair.regenerate");
		await press("common.back");
		await press("settings.mobile.install.pairCta");
		for (const answer of answers) answer();
		await pass(2000);

		expect(screen.getByRole("status").textContent).toContain("Pixel 11");
		expect(ipc.hubPairingOffer).toHaveBeenCalledTimes(1);
	});

	it("takes back a code that was still being drawn when the person left", async () => {
		let drew = (_: unknown) => {};
		ipc.hubPairingOffer.mockImplementationOnce(
			() =>
				new Promise((answer) => {
					drawn += 1;
					drew = answer;
				}),
		);
		await openPairing();
		await press("common.back");
		expect(ipc.hubCodeWithdraw).not.toHaveBeenCalled();

		drew({ payload: "dure-hub:4?o=a", device_id: "phone-1", redeemable_for_ms: LIFETIME_MS });
		await pass(0);
		expect(ipc.hubCodeWithdraw.mock.calls).toEqual([["phone-1", true]]);

		await press("settings.mobile.install.pairCta");
		expect(qr()).not.toBeNull();
		expect(ipc.hubPairingOffer).toHaveBeenCalledTimes(2);
	});

	it("draws none for a step that is gone", async () => {
		let found = (_: unknown) => {};
		ipc.mobilePairingNetworks.mockImplementationOnce(
			() =>
				new Promise((answer) => {
					found = answer;
				}),
		);
		const page = await openPairing();
		page.unmount();
		found([]);
		await pass(0);
		expect(ipc.hubPairingOffer).not.toHaveBeenCalled();
	});

	/** Someone used only the code's SSH invite, and a server they reached is
	 *  off now. The app goes on with it, also once the step is gone. */
	it("names a server that may still let in whoever used the invite, until it doesn't", async () => {
		let changed = () => {};
		ipc.onHubRemovals.mockImplementation(async (told: () => void) => {
			changed = told;
			return () => {};
		});
		const left = [{ name: "build box", failure: "Offline", gone: false }];
		const removal = { deviceId: "phone-1", label: null, cut: true, unsure: null, saved: true };
		await openPairing();
		ipc.hubCodeWithdraw.mockImplementation(async () => {
			ipc.hubRemovals.mockResolvedValue([{ ...removal, left }]);
			changed();
			return "gone";
		});
		await press("settings.mobile.pair.regenerate");
		const said = t("settings.mobile.removals.code.left", { servers: "build box" });
		expect(screen.getByRole("alert").textContent).toContain(said);
		expect(qr()).not.toBeNull();
		await pressOnCode("common.retry");
		expect(ipc.hubRemovalRetry.mock.calls).toEqual([["phone-1"]]);
		expect(ipc.hubRemovalStop).not.toHaveBeenCalled();
		await pressOnCode("settings.mobile.removals.stopAsk");
		await press("settings.mobile.removals.stop");
		expect(ipc.hubRemovalStop.mock.calls).toEqual([["phone-1"]]);
		expect(ipc.hubRemovalRetry).toHaveBeenCalledTimes(1);

		ipc.hubRemovals.mockResolvedValue([]);
		changed();
		await pass(0);
		expect(screen.queryByRole("alert")).toBeNull();
		expect(ipc.hubDeviceRevoke).not.toHaveBeenCalled();
	});

	it("shows no code while the last one could not be taken back, and tries again", async () => {
		await openPairing();
		ipc.hubCodeWithdraw.mockRejectedValueOnce("The backend did not answer");
		await press("settings.mobile.pair.regenerate");
		await press("common.viewErrorDetails");
		expect(screen.getByText("The backend did not answer")).toBeTruthy();
		expect(qr()).toBeNull();

		await press("settings.mobile.pair.regenerate");
		expect(ipc.hubCodeWithdraw.mock.calls).toEqual([["phone-1", true], ["phone-1", true]]);
		expect(qr()).not.toBeNull();
	});

	it("gives an older app the code it reads, and goes back", async () => {
		await openPairing();
		await press("settings.mobile.pair.olderApp");
		expect(ipc.hubCodeWithdraw).toHaveBeenLastCalledWith("phone-1", true);
		expect(ipc.hubDeviceRevoke).not.toHaveBeenCalled();
		expect(ipc.hubPairingOffer.mock.calls[1][3]).toBe(false);
		expect(ipc.hubPairingOffer.mock.calls[1][5]).toBe(true);
		expect(screen.queryByText(/0\.1\.10/)).toBeNull();
		// Its device is listed already, so only the person knows when it is done.
		await pass(4000);
		expect(qr()).not.toBeNull();
		expect(button("common.done")?.disabled).toBe(false);

		// Today's code registered its device when it was drawn, so taking it
		// back removes that device, as "New code" always has for it.
		await press("settings.mobile.pair.useOneTime");
		expect(ipc.hubCodeWithdraw).toHaveBeenLastCalledWith("phone-2", false);
		expect(ipc.hubPairingOffer.mock.calls[2][3]).toBe(true);
		expect(listed).toEqual([]);
	});

	/** The app asked for a one-time code and its backend cannot draw one. */
	it("pairs as before with a backend that draws none", async () => {
		drawsOneTime = false;
		const page = await openPairing();
		expect(qr()).not.toBeNull();
		expect(screen.queryByText(/0\.1\.10/)).toBeNull();
		expect(button("settings.mobile.pair.useOneTime")).toBeNull();
		expect(button("common.done")?.disabled).toBe(false);

		// An unused legacy registration ends with the step too.
		page.unmount();
		expect(ipc.hubCodeWithdraw.mock.calls).toEqual([["phone-1", false]]);
		expect(listed).toEqual([]);
		expect(ipc.hubDeviceRevoke).not.toHaveBeenCalled();
	});
});

describe("the device list", () => {
	it("says when a phone used its code, and whether it ever connected", async () => {
		const minutesAgo = (n: number) => Date.now() - n * 60_000;
		listed = [
			{ device_id: "a", label: "Older" },
			{ device_id: "b", label: "Mine", redeemed: { at_ms: minutesAgo(3), connected: true } },
			{ device_id: "c", label: "Whose", redeemed: { at_ms: minutesAgo(9), connected: false } },
		];
		render(<MobileConnectivityPage />);
		await pass(0);

		const rows = screen.getAllByRole("listitem").map((row) => row.textContent);
		const remove = t("settings.mobile.devices.revoke");
		const ago = (n: number) => t("common.time.minutesAgo", { n });
		expect(rows).toEqual([
			`Older${remove}`,
			`Mine${t("settings.mobile.devices.paired", { age: ago(3) })}${remove}`,
			`Whose${t("settings.mobile.devices.neverConnected", { age: ago(9) })}${remove}`,
		]);
	});
});
