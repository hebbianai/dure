// @vitest-environment jsdom
/** Settings → Mobile → Servers, as it shows once a phone release can pair with
 *  a server (#2247). */
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { StrictMode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PairedDevice } from "@/lib/ipc";
import type { HostPhones } from "@/lib/ipc/hostPhones";

const ipc = vi.hoisted(() => ({
	homeDir: vi.fn(),
	hubCodeWithdraw: vi.fn(),
	hubConnectionOn: vi.fn(),
	hubDeviceRevoke: vi.fn(),
	hubDevices: vi.fn(),
	hubHostAct: vi.fn(),
	hubHostState: vi.fn(),
	hubPairingOffer: vi.fn(),
	hubPushService: vi.fn(),
	hubRemovals: vi.fn(),
	onHubRemovals: vi.fn(),
	mobilePairingNetworks: vi.fn(),
	mobilePairingQr: vi.fn(),
	onHubHostState: vi.fn(),
}));
const hosts = vi.hoisted(() => ({
	hubHostPhones: vi.fn(),
	hubHostPairingOffer: vi.fn(),
	hubHostCodeWithdraw: vi.fn(),
	hubHostPhoneRemove: vi.fn(),
}));
const profiles = vi.hoisted(() => ({ list: vi.fn() }));
vi.mock("@/lib/ipc", () => ipc);
vi.mock("@/lib/ipc/hostPhones", () => hosts);
vi.mock("@/lib/ipc/dureBackendProfiles", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureBackendProfiles")>()),
	listDureBackendProfilesIfAny: profiles.list,
}));
vi.mock("@/lib/platform/backendHostRows", () => ({ hostsCanHaveBackends: () => true }));
vi.mock("@/lib/hub/alertRules", () => ({
	currentHubAlertRules: () => ({ managedAgentDone: true, agentMessages: true }),
}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: vi.fn() }));
vi.mock("@/lib/settings/serverPhones", async (original) => ({
	...(await original<typeof import("@/lib/settings/serverPhones")>()),
	SERVER_PHONES_SINCE: "0.1.14",
}));
vi.mock("@/lib/scheduling/maintenanceLaneInterval", () => ({
	setMaintenanceLaneInterval: (callback: () => void, delay: number) =>
		setInterval(callback, delay),
	clearMaintenanceLaneInterval: (timer: ReturnType<typeof setInterval>) =>
		clearInterval(timer),
}));

import { t } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { useAfterRemoval } from "@/lib/settings/afterRemoval";
import { useStore } from "@/store";
import { MobileConnectivityPage } from "./MobileConnectivityPage";

const LIFETIME_MS = 300_000;
const LAPTOP = "SHA256:laptop";
const unreachable = { code: "backend_transport_ssh_failed", message: "No answer" };

/** A server that keeps its phones and codes as a real one does: by its own
 *  clock, and whatever becomes of its answers. */
class StandIn {
	state: "on" | "needs_update" = "on";
	phones: PairedDevice[] = [];
	online = true;
	/** The next answer is lost after the server did what was asked. */
	losesAnswer = false;
	/** How long an answer is on its way. */
	answerMs = 0;
	/** How long drawing a code takes, before the server draws it. */
	drawMs = 0;
	asked: string[] = [];
	private codes = new Map<string, number>();

	constructor(readonly id: string) {}

	private async answer<T>(question: string, work: () => T): Promise<T> {
		this.asked.push(question);
		if (!this.online) throw unreachable;
		const answer = work();
		if (this.answerMs > 0)
			await new Promise((resolve) => setTimeout(resolve, this.answerMs));
		if (this.losesAnswer) {
			this.losesAnswer = false;
			throw { code: "backend_transport_timeout", message: "Lost" };
		}
		return answer;
	}
	count = (question: string) => this.asked.filter((asked) => asked === question).length;
	list = () =>
		this.answer("list", (): HostPhones & { computer: string | null } => ({
			...(this.state === "on"
				? { state: "on", devices: [...this.phones] }
				: { state: this.state }),
			computer: LAPTOP,
		}));
	async draw() {
		if (this.drawMs > 0) await new Promise((resolve) => setTimeout(resolve, this.drawMs));
		return this.answer("draw", () => {
			const id = `${this.id}_code_${this.count("draw")}`;
			this.codes.set(id, Date.now() + LIFETIME_MS);
			return { payload: `dure-hub:5?o=${id}`, device_id: id, redeemable_for_ms: LIFETIME_MS };
		});
	}
	withdraw = (id: string) =>
		this.answer("withdraw", () => {
			if (this.phones.some((phone) => phone.device_id === id)) return "redeemed";
			return this.codes.delete(id) ? "withdrawn" : "gone";
		});
	remove = (id: string) =>
		this.answer("remove", () => {
			const before = this.phones.length;
			this.phones = this.phones.filter((phone) => phone.device_id !== id);
			return this.phones.length < before;
		});
	/** A phone uses the code drawn last. */
	redeem(label: string, connected = true) {
		const id = `${this.id}_code_${this.count("draw")}`;
		expect(this.codes.get(id) ?? 0, "the server still takes the code").toBeGreaterThan(Date.now());
		this.codes.delete(id);
		this.phones.push({
			device_id: id,
			label,
			redeemed: { at_ms: Date.now(), connected },
		});
	}
	get openCodes() {
		return [...this.codes.values()].filter((end) => end > Date.now()).length;
	}
}

let servers: Record<string, StandIn>;
const onShowBackend = vi.fn();

const phone = (id: string, label: string): PairedDevice => ({ device_id: id, label });
const ssh = (id: string) => ({
	id,
	default: false,
	kind: "ssh",
	target: { source: "ssh", hostId: id, remote: { host: id, port: 22, user: "me" } },
	missingCapabilities: [],
	protocolSupported: true,
});

const wait = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
const settle = () => wait(0);
const open = async () => {
	render(
		<StrictMode>
			<MobileConnectivityPage onShowBackend={onShowBackend} />
		</StrictMode>,
	);
	await settle();
	await settle();
};
const row = (name: string) => {
	// The row's own name comes first; a failure below may name it again, and so
	// may what is said after a removal.
	const found = screen
		.getAllByText(name)
		.map((element) => element.closest("li"))
		.find((item) => item?.closest("[role=status]") === null);
	if (!found) throw new Error(`no row for ${name}`);
	return within(found);
};
const press = async (element: HTMLElement) => {
	fireEvent.click(element);
	await settle();
	await settle();
};
const words = {
	pair: () => t("settings.mobile.servers.pairAction"),
	remove: () => t("settings.mobile.devices.revoke"),
	newCode: () => t("settings.mobile.pair.regenerate"),
	expired: () => t("settings.mobile.pair.expired"),
	qr: () => t("settings.mobile.pair.qrAlt"),
};
const startPairing = () => press(row("box").getByText(words.pair()));
const alerts = () => screen.queryAllByRole("alert").map((alert) => alert.textContent ?? "");

beforeEach(() => {
	vi.useFakeTimers({ now: 1_800_000_000_000 });
	servers = { box: new StandIn("box") };
	profiles.list.mockImplementation(async () => Object.keys(servers).map(ssh));
	ipc.hubDevices.mockResolvedValue([]);
	ipc.hubHostState.mockResolvedValue({ route: "backend", notice: null });
	ipc.onHubHostState.mockResolvedValue(() => {});
	ipc.hubRemovals.mockResolvedValue([]);
	ipc.onHubRemovals.mockResolvedValue(() => {});
	ipc.hubPushService.mockResolvedValue(null);
	ipc.hubConnectionOn.mockResolvedValue(true);
	ipc.homeDir.mockResolvedValue("/home/me");
	ipc.mobilePairingQr.mockResolvedValue({ size: 1, modules: [true] });
	hosts.hubHostPhones.mockImplementation(async (id: string) => servers[id].list());
	hosts.hubHostPairingOffer.mockImplementation((id: string) => servers[id].draw());
	hosts.hubHostCodeWithdraw.mockImplementation(async (id: string, device: string) =>
		servers[id].withdraw(device),
	);
	hosts.hubHostPhoneRemove.mockImplementation(async (id: string, device: string) =>
		servers[id].remove(device),
	);
});

afterEach(() => {
	cleanup();
	vi.useRealTimers();
	vi.clearAllMocks();
	useBackendCompatibilityStore.setState({ backends: [] });
	useAfterRemoval.setState({ removed: false, closed: new Set() });
});

describe("the list", () => {
	it("is not there without a server", async () => {
		servers = {};
		await open();
		expect(screen.queryByText(t("settings.mobile.servers.title"))).toBeNull();
	});

	it("names each server's phones, one that can't be reached beside the others", async () => {
		servers = { away: new StandIn("away"), box: new StandIn("box") };
		servers.away.online = false;
		servers.box.phones = [phone("device_1", "Pixel"), phone("device_2", "iPhone")];
		await open();
		expect(row("box").getByText("Pixel")).toBeTruthy();
		expect(row("box").getByText("iPhone")).toBeTruthy();
		expect(row("away").getByText(t("settings.mobile.servers.unreachable"))).toBeTruthy();
		expect(row("away").queryByText(words.pair())).toBeNull();

		servers.away.online = true;
		servers.away.phones = [phone("device_3", "Back again")];
		await press(row("away").getByText(t("common.retry")));
		expect(row("away").getByText("Back again")).toBeTruthy();
	});

	it("keeps the phones it last knew of a server that went away, and offers no Remove", async () => {
		servers.box.phones = [phone("device_1", "Pixel")];
		await open();
		cleanup();
		servers.box.online = false;
		await open();
		expect(row("box").getByText("Pixel")).toBeTruthy();
		expect(row("box").queryByText(words.remove())).toBeNull();
	});

	it("is there whatever becomes of this computer's own phones", async () => {
		servers.box.phones = [phone("device_1", "Pixel")];
		ipc.hubDevices.mockRejectedValue("unreadable");
		await open();
		expect(screen.getByText(t("settings.mobile.devices.readFailed"))).toBeTruthy();
		expect(row("box").getByText("Pixel")).toBeTruthy();
	});

	it("offers no pairing while this computer's own connection has to be put right", async () => {
		servers.box.phones = [phone("device_1", "Pixel")];
		ipc.hubHostState.mockResolvedValue({
			route: "backend",
			notice: { cause: "broken", detail: "unreadable" },
		});
		await open();
		expect(row("box").getByText(words.remove())).toBeTruthy();
		expect(row("box").queryByText(words.pair())).toBeNull();
	});

	it("sends the person to the server's own row to update it", async () => {
		servers.box.state = "needs_update";
		await open();
		await press(row("box").getByText(t("settings.mobile.servers.showInBackends")));
		expect(onShowBackend.mock.calls).toEqual([["box"]]);
	});

	it("says of a server without Dure what Settings → Backends says, and leads there", async () => {
		servers.box.online = false;
		useBackendCompatibilityStore.setState({
			backends: [{ profileId: "box", remote: ssh("box").target.remote, kind: "gone" }],
		});
		await open();
		expect(row("box").getByText(t("settings.backends.host.gone"))).toBeTruthy();
		expect(row("box").queryByText(t("common.retry"))).toBeNull();
		await press(row("box").getByText(t("settings.mobile.servers.showInBackends")));
		expect(onShowBackend.mock.calls).toEqual([["box"]]);
		// Set up again, it is asked anew by itself.
		servers.box.online = true;
		act(() =>
			useBackendCompatibilityStore.setState({
				backends: [
					{ profileId: "box", remote: ssh("box").target.remote, kind: "current", version: "0.2.147" },
				],
			}),
		);
		await settle();
		expect(row("box").getByText(t("settings.mobile.servers.noPhones"))).toBeTruthy();
	});

	it("names each button by its server, and Remove by the phone too", async () => {
		servers = { box: new StandIn("box"), other: new StandIn("other") };
		for (const server of Object.values(servers)) server.phones = [phone("device_1", "Pixel")];
		await open();
		const names = screen
			.getAllByRole("button")
			.map((button) => button.getAttribute("aria-label"))
			.filter((name) => name !== null);
		expect(new Set(names).size).toBe(names.length);
		expect(names).toContain(
			t("settings.mobile.servers.removePhone", { phone: "Pixel", name: "other" }),
		);
	});
});

describe("which phone it is", () => {
	const drawn = { by: LAPTOP, over_ms: 1_700_000_000_000 };
	const named = (device_id: string) => ({ computer: LAPTOP, device_id });
	const here = (id: string, label: string, box_id?: string): PairedDevice => ({
		...phone(id, label),
		tells_held_hosts: true,
		...(box_id && { held_hosts: [{ box_id, device_id: "there-1" }] }),
	});
	const host = { id: "host-box", name: "box", host: "box", port: 22, user: "me", auth: "key" as const };
	beforeEach(() => {
		useStore.setState({ sshHosts: [host] });
		servers.box.phones = [{ ...phone("there-1", "Pixel"), drawn, known_as: named("here-1") }];
	});
	afterEach(() => useStore.setState({ sshHosts: [] }));
	const waiting = () => t("settings.mobile.servers.match.waiting");

	it("is said until the phone confirmed it, which the page hears by itself", async () => {
		ipc.hubDevices.mockResolvedValue([here("here-1", "My Pixel")]);
		await open();
		expect(row("box").getByText(waiting())).toBeTruthy();
		ipc.hubDevices.mockResolvedValue([here("here-1", "My Pixel", "host-box")]);
		await wait(5_000);
		expect(row("box").queryByText(waiting())).toBeNull();
		// From then on nobody is asked again and again.
		const asked = ipc.hubDevices.mock.calls.length;
		await wait(60_000);
		expect(ipc.hubDevices.mock.calls.length).toBe(asked);
	});

	it("is not judged while this computer's own phones can't be read", async () => {
		ipc.hubDevices.mockRejectedValue("unreadable");
		await open();
		expect(row("box").getByText("Pixel")).toBeTruthy();
		expect(row("box").queryByText(t("settings.mobile.servers.match.notPairedHere"))).toBeNull();
	});

	it("names the phones that aren't confirmed after a removal, with the way to them", async () => {
		let mine = [here("here-1", "My Pixel"), here("here-2", "Old iPhone")];
		ipc.hubDevices.mockImplementation(async () => mine);
		ipc.hubDeviceRevoke.mockImplementation(async (id: string) => {
			mine = mine.filter(({ device_id }) => device_id !== id);
		});
		servers.box.phones.push({ ...phone("there-2", "Galaxy"), drawn });
		const said = () => screen.queryByRole("status")?.textContent ?? "";
		const sentence = (id: string, phones: string) =>
			t(`settings.mobile.servers.${id}`, { phone: phones, name: "box" });
		const removeThere = (label: string) =>
			press(screen.getByRole("button", { name: sentence("removePhone", label) }));
		await open();
		expect(said()).toBe("");
		await press(row("Old iPhone").getByText(words.remove()));
		expect(said()).toContain(sentence("unmatchedSeveral", "Pixel, Galaxy"));

		const scrolled = vi.fn();
		const original = Element.prototype.scrollIntoView;
		Element.prototype.scrollIntoView = scrolled;
		try {
			await press(screen.getByRole("button", { name: sentence("showPhones", "") }));
		} finally {
			Element.prototype.scrollIntoView = original;
		}
		expect(scrolled).toHaveBeenCalledOnce();
		expect(document.activeElement?.textContent).toContain("Pixel");

		await removeThere("Pixel");
		expect(said()).toContain(sentence("unmatched", "Galaxy"));
		await removeThere("Galaxy");
		expect(said()).toBe("");
	});

	it("says it once more after another removal when the person closed it", async () => {
		let mine = ["here-1", "here-2", "here-3"].map((id) => here(id, `Phone ${id}`));
		ipc.hubDevices.mockImplementation(async () => mine);
		ipc.hubDeviceRevoke.mockImplementation(async (id: string) => {
			mine = mine.filter(({ device_id }) => device_id !== id);
		});
		const said = () => screen.getByRole("status").textContent !== "";
		await open();
		await press(row("Phone here-2").getByText(words.remove()));
		expect(said()).toBe(true);
		await press(screen.getByRole("button", { name: `${t("common.close")}: box` }));
		expect(said()).toBe(false);
		expect(row("box").getByText(waiting())).toBeTruthy();
		await press(row("Phone here-3").getByText(words.remove()));
		expect(said()).toBe(true);
	});

	it("ends by itself once the phone confirmed which one it is", async () => {
		let mine = [here("here-1", "My Pixel"), here("here-2", "Old iPhone")];
		ipc.hubDevices.mockImplementation(async () => mine);
		ipc.hubDeviceRevoke.mockImplementation(async () => {
			mine = mine.slice(0, 1);
		});
		await open();
		await press(row("Old iPhone").getByText(words.remove()));
		expect(screen.getByRole("status").textContent).not.toBe("");
		mine = [here("here-1", "My Pixel", "host-box")];
		await wait(5_000);
		expect(screen.getByRole("status").textContent).toBe("");
	});

	it("names the phones of a server that was away once it answers, also on another visit", async () => {
		let mine = [here("here-1", "My Pixel"), here("here-2", "Old iPhone")];
		ipc.hubDevices.mockImplementation(async () => mine);
		ipc.hubDeviceRevoke.mockImplementation(async () => {
			mine = mine.slice(0, 1);
		});
		servers.later = new StandIn("later");
		servers.later.online = false;
		servers.later.phones = [{ ...phone("there-9", "Stranger"), drawn }];
		await open();
		await press(row("Old iPhone").getByText(words.remove()));
		const said = () => screen.getByRole("status").textContent;
		expect(said()).not.toContain("Stranger");
		cleanup();
		servers.later.online = true;
		await open();
		expect(said()).toContain("Stranger");
	});

	it("keeps a removed phone off the list though a look from before answers late", async () => {
		let mine = [here("here-1", "My Pixel"), here("here-2", "Old iPhone")];
		ipc.hubDevices.mockImplementation(async () => mine);
		await open();
		let late: (phones: PairedDevice[]) => void = () => {};
		const before = mine;
		ipc.hubDevices.mockImplementationOnce(() => new Promise((answer) => (late = answer)));
		await wait(5_000);
		ipc.hubDeviceRevoke.mockImplementation(async () => {
			mine = mine.slice(0, 1);
		});
		await press(row("Old iPhone").getByText(words.remove()));
		await act(async () => late(before));
		expect(screen.queryByText("Old iPhone")).toBeNull();
	});

	it("goes on as before when a look at this computer's phones fails", async () => {
		ipc.hubDevices.mockResolvedValue([here("here-1", "My Pixel")]);
		await open();
		ipc.hubDevices.mockRejectedValueOnce("the backend starts again");
		await wait(5_000);
		expect(screen.queryByText(t("settings.mobile.devices.readFailed"))).toBeNull();
		expect(row("box").getByText(waiting())).toBeTruthy();
		ipc.hubDevices.mockResolvedValue([here("here-1", "My Pixel", "host-box")]);
		await wait(5_000);
		expect(row("box").queryByText(waiting())).toBeNull();
	});
});

describe("removing a phone", () => {
	beforeEach(() => {
		servers = { box: new StandIn("box"), other: new StandIn("other") };
		for (const server of Object.values(servers)) server.phones = [phone("device_1", "Pixel")];
	});

	it("takes it from its server alone", async () => {
		await open();
		await press(row("box").getByText(words.remove()));
		expect(row("box").getByText(t("settings.mobile.servers.noPhones"))).toBeTruthy();
		expect(servers.other.phones).toHaveLength(1);
		expect(ipc.hubDeviceRevoke).not.toHaveBeenCalled();
	});

	describe("from this computer", () => {
		const remove = () => row("My Pixel").getByText(t("settings.mobile.devices.revoke"));
		const box = (holds: boolean) => ({ profileId: "box", name: "box", holds });
		beforeEach(() => {
			const known_as = { computer: "SHA256:a", device_id: "here-1" };
			servers.box.phones = [{ ...phone("there-1", "Pixel"), known_as }];
			ipc.hubDevices.mockResolvedValue([phone("here-1", "My Pixel")]);
			ipc.hubDeviceRevoke.mockImplementation(async () => {
				ipc.hubDevices.mockResolvedValue([]);
				return true;
			});
		});

		it("asks the servers that may hold it with the same button", async () => {
			let changed = () => {};
			ipc.onHubRemovals.mockImplementation(async (told: () => void) => {
				changed = told;
				return () => {};
			});
			const removal = { deviceId: "here-1", label: "My Pixel", cut: true, left: [], unsure: null, saved: true };
			ipc.hubRemovals.mockResolvedValue([removal]);
			await open();
			await press(remove());
			expect(ipc.hubDeviceRevoke.mock.calls).toEqual([["here-1", "My Pixel", [box(true)]]]);
			expect(row("My Pixel").getByText(t("settings.mobile.removals.phone.asking"))).toBeTruthy();
			expect(row("box").getByText("Pixel")).toBeTruthy();

			// The server's own row follows once it was asked.
			servers.box.phones = [];
			ipc.hubRemovals.mockResolvedValue([]);
			ipc.hubDevices.mockClear();
			changed();
			await wait(0);
			// A phone another window removed is off the list here too.
			expect(ipc.hubDevices).toHaveBeenCalled();
			expect(screen.queryByText("My Pixel")).toBeNull();
			expect(row("box").getByText(t("settings.mobile.servers.noPhones"))).toBeTruthy();
			expect(row("other").getByText("Pixel")).toBeTruthy();
		});

		it("asks one whose list is still being read too", async () => {
			servers.box.answerMs = 5_000;
			await open();
			await press(remove());
			expect(ipc.hubDeviceRevoke.mock.calls).toEqual([["here-1", "My Pixel", [box(false)]]]);
		});

		it("lets go of the page although the server is still not answering", async () => {
			await open();
			servers.box.answerMs = 60_000;
			ipc.hubDeviceRevoke.mockResolvedValue(true);
			await press(remove());
			expect(screen.queryByText(t("settings.mobile.devices.revoking"))).toBeNull();
		});
	});


	it("goes by the list, also where the answer was lost", async () => {
		await open();
		servers.box.losesAnswer = true;
		await press(row("box").getByText(words.remove()));
		expect(row("box").queryByText("Pixel")).toBeNull();
		expect(alerts()).toEqual([]);
	});

	it("keeps saying so until a list shows that the phone is gone", async () => {
		await open();
		servers.box.online = false;
		await press(row("box").getByText(words.remove()));
		const note = t("settings.mobile.servers.removeFailed", { phone: "Pixel", name: "box" });
		expect(alerts()).toEqual([expect.stringContaining(note)]);
		servers.box.online = true;
		await press(row("box").getByText(t("common.retry")));
		expect(row("box").getByText("Pixel")).toBeTruthy();
		expect(alerts()).toEqual([expect.stringContaining(note)]);
		await press(row("box").getByText(words.remove()));
		expect(row("box").queryByText("Pixel")).toBeNull();
		expect(alerts()).toEqual([]);
	});

	it("is not undone by a server that goes away right after", async () => {
		await open();
		hosts.hubHostPhoneRemove.mockImplementationOnce(async (id: string, device: string) => {
			const removed = await servers[id].remove(device);
			servers[id].online = false;
			return removed;
		});
		await press(row("box").getByText(words.remove()));
		expect(row("box").getByText(t("settings.mobile.servers.unreachable"))).toBeTruthy();
		expect(row("box").queryByText("Pixel")).toBeNull();
	});

	it("says that a phone it could not remove may still reach the server", async () => {
		await open();
		hosts.hubHostPhoneRemove.mockRejectedValue({ code: "x", message: "Refused" });
		await press(row("box").getByText(words.remove()));
		expect(row("box").getByText("Pixel")).toBeTruthy();
		expect(alerts()).toEqual([
			expect.stringContaining(
				t("settings.mobile.servers.removeFailed", { phone: "Pixel", name: "box" }),
			),
		]);
	});
});

describe("a server's code", () => {
	it("is asked for with the server's name and the person's choices, once Pair is pressed", async () => {
		await open();
		expect(hosts.hubHostPairingOffer).not.toHaveBeenCalled();
		await startPairing();
		expect(hosts.hubHostPairingOffer.mock.lastCall).toEqual([
			"box",
			t("settings.hubRelay.defaultDeviceName"),
			"box",
			{ managedAgentDone: true, agentMessages: true },
		]);
		expect(ipc.hubPairingOffer).not.toHaveBeenCalled();
		expect(servers.box.openCodes).toBe(1);
		expect(screen.getByText(t("common.done")).closest("button")?.disabled).toBe(true);
	});

	it.each([0, 5_000])("is taken back on the way out, drawn in %i ms", async (drawMs) => {
		servers.box.drawMs = drawMs;
		await open();
		await startPairing();
		await press(screen.getByText(t("common.back")));
		await wait(2 * drawMs);
		expect(servers.box.openCodes).toBe(0);
		expect(row("box").getByText(words.pair())).toBeTruthy();
	});

	it("shows the phone that used it, and so does the list after", async () => {
		await open();
		await startPairing();
		servers.box.redeem("Pixel");
		await wait(2_000);
		expect(screen.getByText("Pixel")).toBeTruthy();
		await press(screen.getByText(t("common.done")));
		expect(row("box").getByText("Pixel")).toBeTruthy();
	});

	it("is followed by a row that never says there is no phone", async () => {
		await open();
		await startPairing();
		servers.box.redeem("Pixel");
		await wait(2_000);
		servers.box.answerMs = 700;
		const done = screen.getByText(t("common.done"));
		for (const step of [() => press(done), () => wait(600), () => wait(600), () => wait(600)]) {
			await step();
			expect(row("box").getByText("Pixel")).toBeTruthy();
		}
	});

	it("leaves the phone on the row also when the server goes away before Done", async () => {
		await open();
		await startPairing();
		servers.box.redeem("Pixel");
		await wait(2_000);
		servers.box.online = false;
		await press(screen.getByText(t("common.done")));
		expect(row("box").getByText("Pixel")).toBeTruthy();
		expect(row("box").getByText(t("settings.mobile.servers.unreachable"))).toBeTruthy();
	});

	it("never looks unused again once the server said a phone used it", async () => {
		await open();
		await startPairing();
		servers.box.redeem("Pixel");
		// The server says so, and then nothing more.
		hosts.hubHostCodeWithdraw.mockImplementationOnce(async (id: string, device: string) => {
			const outcome = await servers[id].withdraw(device);
			servers[id].online = false;
			return outcome;
		});
		await press(screen.getByText(words.newCode()));
		await wait(60_000);
		expect(screen.queryByLabelText(words.qr())).toBeNull();
		expect(screen.getByText(t("settings.mobile.pair.taken"))).toBeTruthy();
		servers.box.online = true;
		await wait(60_000);
		expect(screen.getByText("Pixel")).toBeTruthy();
	});

	it("brings a phone to the list that used it as the person left", async () => {
		await open();
		await startPairing();
		servers.box.redeem("Pixel");
		await press(screen.getByText(t("common.back")));
		expect(row("box").getByText("Pixel")).toBeTruthy();
	});

	it("leaves the screen by the clock when the server stops answering, and so does the asking", async () => {
		await open();
		await startPairing();
		servers.box.online = false;
		await wait(LIFETIME_MS + 2_000);
		expect(screen.queryByLabelText(words.qr())).toBeNull();
		expect(screen.getByText(words.expired())).toBeTruthy();
		await wait(60_000);
		const asked = servers.box.count("list");
		expect(asked, "rarely while it is silent").toBeLessThan(40);
		await wait(30 * 60_000);
		expect(servers.box.count("list"), "not at all once nobody can use it").toBe(asked);
	});

	it("finds a phone that used it after the page stopped showing it", async () => {
		servers.box.drawMs = 12_000;
		await open();
		await startPairing();
		await wait(12_000);
		// The page counts from before it asked, the server from when it drew.
		await wait(LIFETIME_MS - 4_000);
		expect(screen.getByText(words.expired())).toBeTruthy();
		servers.box.redeem("Pixel");
		await wait(2_000);
		expect(screen.getByText("Pixel")).toBeTruthy();
	});

	it("is replaced by the phone that used it when a new one is asked for", async () => {
		await open();
		await startPairing();
		const drawn = servers.box.count("draw");
		await wait(1_000);
		servers.box.redeem("Pixel");
		await press(screen.getByText(words.newCode()));
		expect(servers.box.count("draw")).toBe(drawn);
		expect(screen.getByText("Pixel")).toBeTruthy();
	});

	it("is not left up once it was asked back, whatever became of the answer", async () => {
		await open();
		await startPairing();
		servers.box.losesAnswer = true;
		await press(screen.getByText(words.newCode()));
		expect(screen.queryByLabelText(words.qr())).toBeNull();
		expect(alerts()).toEqual([
			expect.stringContaining(t("settings.mobile.servers.pair.failed", { name: "box" })),
		]);
		await press(screen.getByText(t("common.retry")));
		expect(alerts()).toEqual([]);
		expect(servers.box.openCodes).toBe(1);
	});

	it("says why there is none, and tries again", async () => {
		await open();
		hosts.hubHostPairingOffer.mockRejectedValueOnce({ code: "x", message: "" });
		hosts.hubHostPairingOffer.mockRejectedValueOnce({
			code: "host_hub_relay_unreachable",
			message: "the relay is full",
		});
		await startPairing();
		expect(alerts()).toEqual([
			expect.stringContaining(t("settings.mobile.servers.pair.noRelay", { name: "box" })),
		]);
		await press(screen.getByText(t("common.retry")));
		expect(alerts()).toEqual([]);
		expect(screen.getByLabelText(words.qr())).toBeTruthy();
	});
});

describe("a stranger's phone that used the code", () => {
	beforeEach(async () => {
		await open();
		await startPairing();
		servers.box.redeem("Not mine");
		await wait(2_000);
	});

	it("is removed before another code shows", async () => {
		await press(screen.getByText(t("settings.mobile.pair.notYours")));
		expect(servers.box.phones).toEqual([]);
		expect(screen.queryByText("Not mine")).toBeNull();
		expect(screen.getByLabelText(words.qr())).toBeTruthy();
	});

	it("leaves no code up that the server has dropped, when the answer was lost", async () => {
		servers.box.losesAnswer = true;
		await press(screen.getByText(t("settings.mobile.pair.notYours")));
		await wait(4_000);
		expect(servers.box.phones).toEqual([]);
		expect(screen.queryByLabelText(words.qr())).toBeNull();
	});

	it("is not forgotten when it could not be removed, and trying again removes it", async () => {
		servers.box.online = false;
		await press(screen.getByText(t("settings.mobile.pair.notYours")));
		expect(screen.getByText("Not mine")).toBeTruthy();
		expect(alerts()).toEqual([
			expect.stringContaining(
				t("settings.mobile.servers.removeFailed", { phone: "Not mine", name: "box" }),
			),
		]);
		servers.box.online = true;
		await press(screen.getByText(t("common.retry")));
		expect(servers.box.phones).toEqual([]);
		expect(alerts()).toEqual([]);
	});
});
