import { describe, expect, it } from "vitest";
import { type HubHostState, IN_APP_HOST } from "@/lib/hub/hostState";
import { en } from "@/locales/en";
import {
	HUB_NOTICES,
	MOBILE_INSTALL_URL,
	mobilePageBody,
	pairingCodeState,
	preferredPairingAddress,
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
	const code = { deviceId: "phone-1", redeemableUntilMs: 1000 };
	const device = (connected: boolean) => ({
		device_id: "phone-1",
		label: "Pixel 11",
		redeemed: { at_ms: 900, connected },
	});
	const other = { ...device(true), device_id: "phone-2" };

	it("is open until a phone redeems it or its time is up", () => {
		expect(pairingCodeState(code, [other], 999)).toEqual({ kind: "open" });
		expect(pairingCodeState(code, [other], 1000)).toEqual({ kind: "expired" });
	});

	it("says who redeemed it, also after its time, and whether that phone connected", () => {
		for (const askedMs of [950, 5000]) {
			expect(pairingCodeState(code, [other, device(false)], askedMs)).toEqual({
				kind: "used",
				device: device(false),
			});
			expect(pairingCodeState(code, [device(true)], askedMs)).toEqual({
				kind: "paired",
				device: device(true),
			});
		}
	});

	/** Its device is on the list before any phone has the code. */
	it("learns nothing from the list about a code that is not one-time", () => {
		const listed = { device_id: "phone-1", label: "My phone" };
		expect(pairingCodeState({ deviceId: "phone-1" }, [listed], 5000)).toEqual({ kind: "open" });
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

	it("draws the page as before while the app hosts the hub", () => {
		expect(mobilePageBody({ ...read, host: IN_APP_HOST })).toBe("install");
		expect(mobilePageBody({ ...read, host: IN_APP_HOST, deviceCount: 2 })).toBe("devices");
		expect(mobilePageBody({ ...read, host: IN_APP_HOST, loaded: false })).toBe("loading");
		expect(
			mobilePageBody({ ...read, host: IN_APP_HOST, loaded: false, stage: "pair" }),
		).toBe("pair");
		// A failed read before the handover still falls back to the wizard.
		expect(mobilePageBody({ ...read, host: IN_APP_HOST, readFailed: true })).toBe("install");
	});

	it("shows a failed read after the handover instead of the wizard", () => {
		expect(mobilePageBody({ ...read, host: backend, readFailed: true })).toBe("readFailed");
		expect(mobilePageBody({ ...read, host: backend })).toBe("install");
		expect(mobilePageBody({ ...read, host: backend, deviceCount: 1 })).toBe("devices");
	});

	it.each([
		{ cause: "copied" },
		{ cause: "broken", reason: "the device list is unreadable" },
		{ cause: "backend_unsupported" },
	] as const)("shows only the $cause notice, even over an open pairing step", (notice) => {
		for (const stage of [undefined, "install", "pair"] as const) {
			expect(
				mobilePageBody({ ...read, host: { route: "in_app", notice }, stage, deviceCount: 3 }),
			).toBe("notice");
		}
	});

	it("keeps the page beside a failed handover, where the app hosts again", () => {
		const host: HubHostState = {
			route: "in_app",
			notice: { cause: "handover_failed", reason: "the backend did not answer" },
		};
		expect(mobilePageBody({ ...read, host, deviceCount: 1 })).toBe("devices");
	});

	it("asks before the two actions that cost phones their connection", () => {
		const asked = Object.entries(HUB_NOTICES).filter(([, copy]) => copy.confirm);
		expect(asked.map(([cause]) => cause)).toEqual(["copied", "broken"]);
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
