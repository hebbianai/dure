/**
 * 설정 → 모바일이 고르는 값들. Figma `dure-UI` 3326:87446 / 87594 / 87746.
 *
 * 화면에서 뺀 이유는 둘 다 판단이기 때문이다 — 어느 주소를 폰에게 알릴지, 어느
 * 링크를 QR로 그릴지. 컴포넌트 안에 있으면 렌더 없이는 확인할 수 없다.
 */

import type { HubHostNotice, HubHostState } from "@/lib/hub/hostState";
import type { DeviceAlerts, NetworkChoice, PairedDevice, PushServiceInUse } from "@/lib/ipc";
import { pathFromHome } from "@/lib/ui/homePath";

/** Name an SSH server the same way before and after pairing. */
export function pairingServerLabels(hosts: readonly import("@/types").SshHostConfig[]) {
	const names = hosts.map(({ name, host }) => name.trim() || host);
	const counts = new Map<string, number>();
	for (const name of names) counts.set(name, (counts.get(name) ?? 0) + 1);
	return hosts.map(({ id, host, user }, index) => {
		const name = names[index];
		const account = counts.get(name) === 1 ? undefined : `${user}@${host}`;
		return { id, name, account, label: account ? `${name} ${account}` : name };
	});
}

export function pairingNeedsUpdate(error: string): boolean {
	return error === "hmux_pairing_update_required" ||
		error.includes("hmux_independent_install_pairing_capability_unavailable");
}

export type MobilePlatform = "ios" | "android";

/**
 * 폰이 앱을 받는 곳.
 *
 * 아직 두 플랫폼이 같은 곳을 가리킨다 — 이 앱은 스토어에 없고, 지금 실제로 앱이
 * 놓이는 자리는 릴리스 피드 하나다(랜딩의 내려받기 버튼과 같은 주소). 스토어가
 * 생기면 고칠 곳은 이 표 한 줄이고, 탭·QR·복사는 이미 플랫폼별로 갈라져 있다.
 */
export const MOBILE_INSTALL_URL: Record<MobilePlatform, string> = {
	ios: "https://github.com/hebbianai/hebbian-releases/releases/latest",
	android: "https://github.com/hebbianai/hebbian-releases/releases/latest",
};

/**
 * Whether a Windows computer's backend turns its phone hub on (#1954). Until
 * it does, the page says so there and offers nothing.
 */
export const PHONES_ON_WINDOWS: boolean = false;

/** A moment on both of the page's clocks: the wall clock can be set back,
 *  and the monotonic one may stand still while the computer sleeps. */
export interface Moment {
	wallMs: number;
	monoMs: number;
}

/** Now, on both clocks. */
export const momentNow = (): Moment => ({ wallMs: Date.now(), monoMs: performance.now() });

export const momentAfter = (start: Moment, ms: number): Moment => ({
	wallMs: start.wallMs + ms,
	monoMs: start.monoMs + ms,
});

/** A pairing code as the page follows it. */
export interface PairingCode {
	/** The device the hub lists once the phone redeems the code. */
	deviceId: string;
	/** When a one-time code ends, counted from before it was asked for, so the
	 *  page never shows a code the hub has dropped. */
	endsAt: Moment;
	/** The last moment the hub could still take it, counted from its answer:
	 *  the hub drew it somewhere in between. A phone that uses it after the
	 *  page stopped showing it is still found until then. */
	takenUntil: Moment;
	/** The hub said that a phone has used it. It is never open again. */
	used?: true;
}

const isPast = (moment: Moment, now: Moment) =>
	now.wallMs >= moment.wallMs || now.monoMs >= moment.monoMs;

/** Whether a one-time code has ended at `now`, on either clock. */
export function codeEnded(code: PairingCode, now: Moment): boolean {
	return isPast(code.endsAt, now);
}

/** Whether no phone can use a one-time code any more at `now`. */
export function codeSpent(code: PairingCode, now: Moment): boolean {
	return isPast(code.takenUntil, now);
}

/** How long after a phone used a code the page keeps looking for its first
 *  connection. The phone may repeat a lost answer for five minutes; past
 *  that, the device list shows it. */
const WATCH_USED_MS = 10 * 60_000;

/**
 * What has become of a code.
 * - `used`: a phone redeemed it and has not connected with what it got. The
 *   answer may have been lost, so the person may still need a new code.
 * - `paired`: that phone has connected.
 * - `taken`: the hub said that a phone used it, and not yet which.
 */
export type PairingCodeState =
	| { kind: "open" }
	| { kind: "taken" }
	| { kind: "expired" }
	| { kind: "used" | "paired"; device: PairedDevice };

/**
 * The state of `code` by a device list asked for when the code had `ended` or
 * not. A device whose record lost the redemption (an older build rewrote the
 * list) reads as paired: nothing says it did not connect.
 */
export function pairingCodeState(
	code: PairingCode,
	devices: readonly PairedDevice[],
	ended: boolean,
): PairingCodeState {
	const device = devices.find((device) => device.device_id === code.deviceId);
	if (device) return { kind: (device.redeemed?.connected ?? true) ? "paired" : "used", device };
	return { kind: ended ? "expired" : "open" };
}

/** Whether nothing about the code is worth reading the list for again. `spent`:
 *  the list was asked for when no phone could use the code any more. `usedForMs`:
 *  how long the page has seen a phone use it, by its own clock. */
export function pairingCodeSettled(
	state: PairingCodeState,
	{ spent, usedForMs }: { spent: boolean; usedForMs: number },
): boolean {
	switch (state.kind) {
		case "paired":
			return true;
		case "taken":
		case "used":
			return usedForMs > WATCH_USED_MS;
		case "expired":
			return spent;
		default:
			return false;
	}
}

/**
 * 폰에게 알릴 주소.
 *
 * Tailscale 주소와 `bridge*`(도커·VM이 만드는 가상 인터페이스)를 뒤로 미룬다.
 * 둘 다 이 기계의 진짜 주소지만 폰이 같은 망에 있어도 닿지 않는 경우가 흔하고,
 * 첫 페어링이 실패하면 사용자는 그 이유를 화면에서 알 수 없다. 하나도 남지
 * 않으면 첫 번째라도 돌려준다 — 주소 없이 만든 제안은 백엔드가 거절한다.
 */
export function preferredPairingAddress(networks: readonly NetworkChoice[]): string {
	const direct = networks.find(
		(network) => !network.tailnet && !network.interface.startsWith("bridge"),
	);
	return (direct ?? networks[0])?.address ?? "";
}

/**
 * 문장 안에 버튼 하나를 넣기 위한 쪼개기.
 *
 * "또는 {link}로 폰에 직접 보내세요."처럼 링크가 문장 *가운데* 있는 카피가
 * 있고, 어순은 언어마다 다르다. 세 개의 키로 이어 붙이면 번역자가 어순을 바꿀
 * 수 없다 — 한 문장을 자리표시자로 두고 여기서 앞뒤로 가른다.
 */
export function splitAroundPlaceholder(
	sentence: string,
	placeholder = "{link}",
): { before: string; after: string } {
	const at = sentence.indexOf(placeholder);
	// 자리표시자가 없는 번역은 문장을 통째로 앞에 둔다. 링크가 사라지는 편이
	// 문장이 깨지는 것보다 낫고, 그 상태는 카탈로그를 고치면 끝난다.
	if (at < 0) return { before: sentence, after: "" };
	return {
		before: sentence.slice(0, at),
		after: sentence.slice(at + placeholder.length),
	};
}

/** A step of the pairing wizard the person opened themselves. */
export type MobileStage = "install" | "servers" | "pair";

/**
 * What the page body draws.
 * - `notice`: phones cannot connect, and pairing here would not help.
 * - `readFailed`: the backend holds the device list and could not read it.
 * - `loading`: the list has not been read yet, or nothing serves the phones
 *   yet.
 */
export type MobilePageBody =
	| MobileStage
	| "devices"
	| "notice"
	| "readFailed"
	| "loading"
	| "waiting";

/**
 * The page body for what the host task published and what the device read
 * returned (#1246, design v2 4.6).
 *
 * While nothing serves the phones (`waiting`), nothing is offered: a pairing
 * then could give the backend a second identity. The page says it is getting
 * the connection ready for as long as that lasts; a failure is a notice. An empty list from a failed read would
 * invite pairing a phone that is still paired, so the failure is what the
 * page shows.
 */
export function mobilePageBody({
	host,
	stage,
	loaded,
	deviceCount,
	readFailed,
}: {
	host: HubHostState;
	stage: MobileStage | undefined;
	loaded: boolean;
	deviceCount: number;
	readFailed: boolean;
}): MobilePageBody {
	if (host.notice) return "notice";
	if (host.route === "waiting") return "waiting";
	if (stage === "pair") return "pair";
	if (!loaded) return "loading";
	if (stage) return stage;
	if (readFailed) return "readFailed";
	return deviceCount > 0 ? "devices" : "install";
}

/** One cause's sentence and confirmation, as translation IDs. */
export interface HubNoticeCopy {
	/** The one sentence, in words. A notice's reason, the backend's own,
	 *  goes behind the failure detail affordance instead. */
	sentence: string;
	/** The action's label, where the cause has one (`HUB_NOTICE_ACTION`). */
	action?: string;
	/** Asked before an action that costs something. `destructive` when the
	 *  cost is every phone's pairing. */
	confirm?: { title: string; description: string; destructive?: boolean };
	/** The action gives this computer's hub a new identity, which also cuts
	 *  off every member of a team workspace it hosts until they are invited
	 *  again (#1286 amendment: the Start over screen warns while one is). */
	resetsIdentity?: true;
}

export const HUB_NOTICES: Record<HubHostNotice["cause"], HubNoticeCopy> = {
	copied: {
		sentence: "settings.mobile.connection.copied",
		action: "settings.mobile.connection.turnOnHere",
		confirm: {
			title: "settings.mobile.connection.turnOnHereTitle",
			description: "settings.mobile.connection.turnOnHereDescription",
		},
	},
	broken: {
		sentence: "settings.mobile.connection.broken",
		action: "settings.mobile.connection.startOver",
		confirm: {
			title: "settings.mobile.connection.startOverTitle",
			description: "settings.mobile.connection.startOverDescription",
			destructive: true,
		},
		resetsIdentity: true,
	},
	backend_unsupported: {
		sentence: "settings.mobile.connection.backendUnsupported",
		action: "settings.mobile.connection.useThisAppsBackend",
	},
	handover_failed: {
		sentence: "settings.mobile.connection.handoverFailed",
		action: "common.retry",
	},
	lock_failed: { sentence: "settings.mobile.connection.lockFailed" },
	mutes_unreadable: { sentence: "settings.mobile.connection.mutesUnreadable" },
};

/** What Settings → Mobile says about where phone alerts go: a translation ID
 * and its values, and whether it is a fault. */
export interface PushServiceLine {
	id: string;
	values: Record<string, string>;
	/** A custom service is a setup the person chose and reads as a note; a
	 *  file that can't be used is the one fault. */
	fault: boolean;
}

/** Nothing for the official service. A custom one is named, because it
 * receives the alert tokens of every paired phone. A file that can't be used
 * turns alerts off: the line names it, from `home`, and the way out (#660). */
export function pushServiceLine(
	inUse: PushServiceInUse | null | undefined,
	home: string | null,
): PushServiceLine | undefined {
	switch (inUse?.kind) {
		case "custom":
			return {
				id: "settings.mobile.pushService.custom",
				values: { origin: inUse.origin },
				fault: false,
			};
		case "unusable":
			return {
				id: "settings.mobile.pushService.unusable",
				values: { file: pathFromHome(inUse.file, home) },
				fault: true,
			};
		default:
			return undefined;
	}
}

/** One phone's alert line in Settings → Mobile: translation IDs and their
 *  values, read in order, and whether it asks for something on the phone. */
export interface DeviceAlertLine {
	parts: { id: string; values?: Record<string, string> }[];
	attention: boolean;
}

/** How long before a phone's grant ends its row asks for Dure to be opened
 *  on it: alerts stop then unless it is. */
const RENEW_SOON_SECONDS = 3 * 24 * 60 * 60;

/** What the line says of a phone's alerts at `nowSeconds` (#660): on, of
 *  every kind or approvals only, and in a grant's last days by when to open
 *  Dure on the phone; paused until it does; a phone to update; or off.
 *  Nothing when the computer does not say, or names a state this app does
 *  not know. `date` formats Unix seconds. */
export function deviceAlertLine(
	alerts: DeviceAlerts | undefined,
	nowSeconds: number,
	date: (unixSeconds: number) => string,
): DeviceAlertLine | undefined {
	switch (alerts?.state) {
		case "on": {
			const renewSoon =
				alerts.renews_by !== undefined && alerts.renews_by - nowSeconds <= RENEW_SOON_SECONDS;
			return {
				parts: [
					{
						id:
							alerts.preference === "approvals"
								? "settings.mobile.devices.alerts.approvals"
								: "settings.mobile.devices.alerts.all",
					},
					...(renewSoon && alerts.renews_by !== undefined
						? [
								{
									id: "settings.mobile.devices.alerts.renewSoon",
									values: { date: date(alerts.renews_by) },
								},
							]
						: []),
				],
				attention: false,
			};
		}
		case "paused":
			return { parts: [{ id: "settings.mobile.devices.alerts.paused" }], attention: true };
		case "update_phone":
			return {
				parts: [{ id: "settings.mobile.devices.alerts.updatePhone" }],
				attention: true,
			};
		case "off":
			return { parts: [{ id: "settings.mobile.devices.alerts.off" }], attention: false };
		default:
			return undefined;
	}
}

/** Only this computer's hub and a recording Hmux can act on a phone's submission.
 * `serverKeys` is null while the backend doesn't answer: a phone that
 * redeemed a code then gets no advice, least of all to pair again. Nor does
 * one whose invitation still runs, since that may be giving it a key. */
export function deviceAccessLine(
	device: PairedDevice,
	recorded: boolean,
	serverKeys: boolean | null,
	inviting = false,
) {
	const { redeemed, servers } = device;
	const supported = serverKeys && !device.known_as;
	if (supported && servers?.refused) return "settings.mobile.access.keyConflict";
	if (recorded || inviting) return undefined;
	if (serverKeys === null && redeemed && !device.known_as) return undefined;
	if (!supported || !redeemed) return "settings.mobile.access.noKey";
	if (servers?.source) return undefined;
	if (!redeemed.connected || servers?.needs_server_key || servers?.sends_server_key) {
		return "settings.mobile.access.openPhone";
	}
	return "settings.mobile.access.updatePhone";
}
