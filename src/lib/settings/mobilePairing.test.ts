import { describe, expect, it } from "vitest";
import { HUB_NOTICE_ACTION, type HubHostState, WAITING_HOST } from "@/lib/hub/hostState";
import { en } from "@/locales/en";
import {
	HUB_NOTICES,
	MOBILE_INSTALL_URL,
	codeEnded,
	mobilePageBody,
	pairingCodeSettled,
	pairingCodeState,
	deviceAlertLine,
	deviceAccessLine,
	preferredPairingAddress,
	pushServiceLine,
	splitAroundPlaceholder,
} from "./mobilePairing";

const network = (address: string, iface: string, tailnet = false) => ({
	address,
	interface: iface,
	tailnet,
});

describe("preferredPairingAddress", () => {
	/** 테일넷 주소로 페어링한 폰은 같은 와이파이에서도 닿지 않는 일이 흔하다. */
	it("테일넷과 브리지보다 실제 랜 주소를 먼저 고른다", () => {
		expect(
			preferredPairingAddress([
				network("100.64.1.2", "utun3", true),
				network("192.168.0.14", "bridge100"),
				network("192.168.0.11", "en0"),
			]),
		).toBe("192.168.0.11");
	});

	/** 주소 없이 만든 제안은 백엔드가 거절한다 — 하나뿐이면 그거라도 준다. */
	it("고를 것이 테일넷뿐이면 그것을 준다", () => {
		expect(preferredPairingAddress([network("100.64.1.2", "utun3", true)])).toBe(
			"100.64.1.2",
		);
	});

	it("아무 주소도 없으면 빈 문자열", () => {
		expect(preferredPairingAddress([])).toBe("");
	});
});

describe("splitAroundPlaceholder", () => {
	it("문장 가운데의 자리표시자를 앞뒤로 가른다", () => {
		expect(splitAroundPlaceholder("또는 {link}로 폰에 직접 보내세요.")).toEqual({
			before: "또는 ",
			after: "로 폰에 직접 보내세요.",
		});
	});

	/** 링크 하나가 빠지는 편이 문장이 깨지는 것보다 낫다. */
	it("자리표시자가 없는 번역은 문장을 그대로 앞에 둔다", () => {
		expect(splitAroundPlaceholder("Send it to your phone.")).toEqual({
			before: "Send it to your phone.",
			after: "",
		});
	});
});

describe("pairingCodeState", () => {
	const endsAt = { wallMs: 1000, monoMs: 50 };
	const code = { deviceId: "phone-1", endsAt, takenUntil: endsAt };
	const device = (connected: boolean) => ({
		device_id: "phone-1",
		label: "Pixel 11",
		redeemed: { at_ms: 900, connected },
	});
	const other = { ...device(true), device_id: "phone-2" };

	it("is open until a phone redeems it or its time is up", () => {
		expect(pairingCodeState(code, [other], false)).toEqual({ kind: "open" });
		expect(pairingCodeState(code, [other], true)).toEqual({ kind: "expired" });
	});

	it("says who redeemed it, also after its time, and whether that phone connected", () => {
		for (const ended of [false, true]) {
			expect(pairingCodeState(code, [other, device(false)], ended)).toEqual({
				kind: "used",
				device: device(false),
			});
			expect(pairingCodeState(code, [device(true)], ended)).toEqual({
				kind: "paired",
				device: device(true),
			});
		}
	});

	/** An older build rewrote the list without the redemption. */
	it("takes a device without a redemption record for paired", () => {
		const rewritten = { device_id: "phone-1", label: "Pixel 11" };
		expect(pairingCodeState(code, [rewritten], false)).toEqual({
			kind: "paired",
			device: rewritten,
		});
	});

	/** A clock set back, or a computer that slept, never keeps a code alive. */
	it("ends a code on whichever clock gets there first", () => {
		expect(codeEnded(code, { wallMs: 999, monoMs: 49 })).toBe(false);
		expect(codeEnded(code, { wallMs: 1000, monoMs: 0 })).toBe(true);
		expect(codeEnded(code, { wallMs: 0, monoMs: 50 })).toBe(true);
		expect(codeEnded(code, { wallMs: 9e12, monoMs: 9e12 })).toBe(true);
	});

	it("stops looking once nothing can change, or the phone stayed quiet", () => {
		const used = { kind: "used" as const, device: device(false) };
		const seen = { spent: false, usedForMs: 0 };
		expect(pairingCodeSettled({ kind: "open" }, { spent: true, usedForMs: 9e12 })).toBe(false);
		// A phone may still use a code the page no longer shows.
		expect(pairingCodeSettled({ kind: "expired" }, seen)).toBe(false);
		expect(pairingCodeSettled({ kind: "expired" }, { ...seen, spent: true })).toBe(true);
		expect(pairingCodeSettled({ kind: "paired", device: device(true) }, seen)).toBe(true);
		expect(pairingCodeSettled(used, { ...seen, usedForMs: 10 * 60_000 })).toBe(false);
		expect(pairingCodeSettled(used, { ...seen, usedForMs: 10 * 60_000 + 1 })).toBe(true);
	});
});

describe("MOBILE_INSTALL_URL", () => {
	it("두 플랫폼 모두 실제로 존재하는 주소를 가리킨다", () => {
		for (const url of Object.values(MOBILE_INSTALL_URL)) {
			expect(url).toMatch(/^https:\/\//);
		}
	});
});

describe("mobilePageBody", () => {
	const read = { stage: undefined, loaded: true, deviceCount: 0, readFailed: false };
	const backend: HubHostState = { route: "backend", notice: null };

	it("offers nothing but the waiting line while nothing serves the phones", () => {
		for (const stage of [undefined, "install", "servers", "pair"] as const) {
			for (const readFailed of [false, true]) {
				expect(
					mobilePageBody({ ...read, host: WAITING_HOST, stage, readFailed, deviceCount: 2 }),
				).toBe("waiting");
			}
		}
	});

	it("draws the backend's list, and a failed read instead of the wizard", () => {
		expect(mobilePageBody({ ...read, host: backend })).toBe("install");
		expect(mobilePageBody({ ...read, host: backend, deviceCount: 2 })).toBe("devices");
		expect(mobilePageBody({ ...read, host: backend, loaded: false })).toBe("loading");
		expect(mobilePageBody({ ...read, host: backend, loaded: false, stage: "pair" })).toBe(
			"pair",
		);
		expect(mobilePageBody({ ...read, host: backend, readFailed: true })).toBe("readFailed");
	});

	it.each([
		{ route: "backend", notice: { cause: "copied" } },
		{ route: "backend", notice: { cause: "broken", reason: "the device list is unreadable" } },
		{ route: "waiting", notice: { cause: "backend_unsupported" } },
		{ route: "waiting", notice: { cause: "handover_failed", reason: "disk full" } },
		{ route: "backend", notice: { cause: "lock_failed", file: "/l", reason: "denied" } },
		{ route: "backend", notice: { cause: "mutes_unreadable", reason: "busy" } },
	] as const)("shows only the $notice.cause notice, even over an open pairing step", (host) => {
		for (const stage of [undefined, "install", "servers", "pair"] as const) {
			expect(mobilePageBody({ ...read, host, stage, deviceCount: 3 })).toBe("notice");
		}
	});

	it("asks before the two actions that cost phones their connection", () => {
		const asked = Object.entries(HUB_NOTICES).filter(([, copy]) => copy.confirm);
		expect(asked.map(([cause]) => cause)).toEqual(["copied", "broken"]);
	});

	it("labels an action exactly where the cause has one", () => {
		for (const [cause, copy] of Object.entries(HUB_NOTICES)) {
			const action = HUB_NOTICE_ACTION[cause as keyof typeof HUB_NOTICE_ACTION];
			expect(copy.action !== undefined, cause).toBe(action !== null);
		}
	});

	// The page hands these IDs to t() through the table, which the catalog
	// coverage scan cannot follow.
	it("names only IDs the catalog has", () => {
		for (const copy of Object.values(HUB_NOTICES)) {
			const ids = [copy.sentence, copy.action, copy.confirm?.title, copy.confirm?.description];
			for (const id of ids.filter((id) => id !== undefined)) {
				expect(en[id], id).toBeTypeOf("string");
			}
		}
	});
});

describe("pushServiceLine", () => {
	const home = "/Users/dev";

	it("says nothing of the official service, or of one a host does not name", () => {
		for (const inUse of [{ kind: "official" } as const, null, undefined]) {
			expect(pushServiceLine(inUse, home)).toBeUndefined();
		}
	});

	it("names a custom service by its origin, as a note", () => {
		expect(
			pushServiceLine({ kind: "custom", origin: "https://push.example.org" }, home),
		).toEqual({
			id: "settings.mobile.pushService.custom",
			values: { origin: "https://push.example.org" },
			fault: false,
		});
	});

	it("names a file that can't be used from home, as the one fault", () => {
		const file = "/Users/dev/.dure/hub-push-service.json";
		expect(pushServiceLine({ kind: "unusable", file }, home)).toEqual({
			id: "settings.mobile.pushService.unusable",
			values: { file: "~/.dure/hub-push-service.json" },
			fault: true,
		});
		// Without a home the path stays whole.
		expect(pushServiceLine({ kind: "unusable", file }, null)?.values).toEqual({ file });
	});

	it("names only IDs the catalog has", () => {
		for (const inUse of [
			{ kind: "custom", origin: "https://a" } as const,
			{ kind: "unusable", file: "/a" } as const,
		]) {
			const id = pushServiceLine(inUse, home)?.id ?? "";
			expect(en[id], id).toBeTypeOf("string");
		}
	});
});

describe("deviceAlertLine", () => {
	const date = (unixSeconds: number) => `day ${unixSeconds}`;
	const DAY = 24 * 60 * 60;
	const now = 1_800_000_000;

	it("says only what alerts reach a phone while its grant has days to go", () => {
		expect(
			deviceAlertLine({ state: "on", preference: "all", renews_by: now + 3 * DAY + 1 }, now, date),
		).toEqual({ parts: [{ id: "settings.mobile.devices.alerts.all" }], attention: false });
		expect(deviceAlertLine({ state: "on", preference: "approvals" }, now, date)).toEqual({
			parts: [{ id: "settings.mobile.devices.alerts.approvals" }],
			attention: false,
		});
	});

	it("in a grant's last three days says by when to open Dure on the phone", () => {
		expect(
			deviceAlertLine({ state: "on", preference: "approvals", renews_by: now + 3 * DAY }, now, date),
		).toEqual({
			parts: [
				{ id: "settings.mobile.devices.alerts.approvals" },
				{
					id: "settings.mobile.devices.alerts.renewSoon",
					values: { date: `day ${now + 3 * DAY}` },
				},
			],
			attention: false,
		});
	});

	it("asks for something on the phone when alerts do not reach it", () => {
		expect(deviceAlertLine({ state: "paused" }, now, date)).toEqual({
			parts: [{ id: "settings.mobile.devices.alerts.paused" }],
			attention: true,
		});
		expect(deviceAlertLine({ state: "update_phone" }, now, date)).toEqual({
			parts: [{ id: "settings.mobile.devices.alerts.updatePhone" }],
			attention: true,
		});
	});

	it("says alerts are off, and nothing when the computer does not say", () => {
		expect(deviceAlertLine({ state: "off" }, now, date)).toEqual({
			parts: [{ id: "settings.mobile.devices.alerts.off" }],
			attention: false,
		});
		expect(deviceAlertLine(undefined, now, date)).toBeUndefined();
		expect(deviceAlertLine({ state: "unknown" }, now, date)).toBeUndefined();
	});

	it("names only IDs the catalog has", () => {
		for (const alerts of [
			{ state: "on", preference: "all", renews_by: now },
			{ state: "on", preference: "approvals" },
			{ state: "paused" },
			{ state: "update_phone" },
			{ state: "off" },
		] as const) {
			for (const part of deviceAlertLine(alerts, now, date)?.parts ?? []) {
				expect(en[part.id], part.id).toBeTypeOf("string");
			}
		}
	});
});

describe("deviceAccessLine", () => {
	const earlier = { device_id: "one", label: "Phone" };
	const opened = { ...earlier, redeemed: { at_ms: 1, connected: true } };
	const waiting = { ...earlier, redeemed: { at_ms: 1, connected: false } };

	it("explains a conflicting key even with a record", () => {
		for (const recorded of [true, false]) {
			expect(deviceAccessLine({ ...waiting, servers: { refused: true } }, recorded, true))
				.toBe("settings.mobile.access.keyConflict");
		}
	});

	it("asks to open the app only while waiting for a key", () => {
		expect(deviceAccessLine(waiting, false, true)).toBe("settings.mobile.access.openPhone");
		expect(deviceAccessLine({ ...opened, servers: { needs_server_key: true } }, false, true))
			.toBe("settings.mobile.access.openPhone");
		expect(deviceAccessLine({ ...opened, servers: { sends_server_key: true } }, false, true))
			.toBe("settings.mobile.access.openPhone");
	});

	it("distinguishes an older app from an earlier pairing", () => {
		expect(deviceAccessLine(opened, false, true)).toBe("settings.mobile.access.updatePhone");
		expect(deviceAccessLine({ ...opened, servers: { sends_server_key: false } }, false, true))
			.toBe("settings.mobile.access.updatePhone");
		expect(deviceAccessLine(earlier, false, true)).toBe("settings.mobile.access.noKey");
	});

	it("stays quiet while recording a received key or after setup", () => {
		expect(deviceAccessLine({ ...waiting, servers: { source: "redemption" } }, false, true)).toBeUndefined();
		expect(deviceAccessLine({ ...opened, servers: { source: "later" } }, false, true)).toBeUndefined();
		expect(deviceAccessLine(opened, true, true)).toBeUndefined();
	});

	it("gives a redeemed phone no advice while the backend doesn't answer", () => {
		for (const phone of [opened, waiting, { ...opened, servers: { refused: true } }]) {
			expect(deviceAccessLine(phone, false, null)).toBeUndefined();
		}
		expect(deviceAccessLine(earlier, false, null)).toBe("settings.mobile.access.noKey");
	});

	it("gives no advice but a conflict while the phone's invitation runs", () => {
		for (const phone of [earlier, opened, waiting]) {
			expect(deviceAccessLine(phone, false, true, true)).toBeUndefined();
		}
		expect(deviceAccessLine({ ...opened, servers: { refused: true } }, false, true, true))
			.toBe("settings.mobile.access.keyConflict");
	});

	it("keeps the old advice without local recording support", () => {
		const host = { ...opened, known_as: { computer: "desktop", device_id: "two" } };
		expect(deviceAccessLine(host, false, true)).toBe("settings.mobile.access.noKey");
		for (const phone of [opened, waiting, { ...opened, servers: { refused: true } }]) {
			expect(deviceAccessLine(phone, false, false)).toBe("settings.mobile.access.noKey");
			expect(deviceAccessLine(phone, true, false)).toBeUndefined();
		}
	});
});
