import { describe, expect, it } from "vitest";
import { t } from "@/lib/i18n";
import type { PairedDevice } from "@/lib/ipc";
import type { DureBackendProfileSummary } from "@/lib/ipc/dureBackendProfiles";
import type { SshHostConfig } from "@/types";
import {
	anyMayConfirm,
	pairingRefusalLine,
	phoneMatch,
	phoneMatchCopy,
	phoneServers,
	refusalDetails,
	SERVER_PHONES_SINCE,
	type ServerPhonesRead,
	serverRowCopy,
	serversToAsk,
	unmatchedPhones,
} from "./serverPhones";

const profile = (id: string, kind: "local" | "ssh", host = `${id}.example`) =>
	({
		id,
		default: false,
		kind,
		target:
			kind === "local"
				? { source: "local", hostId: "local" }
				: { source: "ssh", hostId: id, remote: { host, port: 22, user: "me" } },
		missingCapabilities: [],
		protocolSupported: true,
	}) as DureBackendProfileSummary;

const host = (id: string, name: string, address: string) =>
	({ id, name, host: address, port: 22, user: "me", auth: "agent" }) as unknown as SshHostConfig;

describe("the servers a phone can pair with", () => {
	it("stay hidden until a phone release can pair with one", () => {
		expect(SERVER_PHONES_SINCE).toBeUndefined();
	});

	it("are every backend but this computer's own, by the Host's name", () => {
		expect(
			phoneServers(
				[profile("zeta", "ssh"), profile("local", "local"), profile("box", "ssh")],
				[host("h1", "Build box", "box.example")],
			),
		).toEqual([
			{ profileId: "box", name: "Build box", hostId: "h1" },
			{ profileId: "zeta", name: "zeta" },
		]);
	});

	it("name no server after a Host that several profiles reach", () => {
		const twins = [profile("box", "ssh", "box.example"), profile("box-old", "ssh", "box.example")];
		expect(phoneServers(twins, [host("h1", "Build box", "box.example")])).toEqual([
			{ profileId: "box", name: "box" },
			{ profileId: "box-old", name: "box-old" },
		]);
	});

	it("say how things are, and offer the one thing that helps", () => {
		const phone = { device_id: "device_1", label: "Pixel" };
		const said = (read: ServerPhonesRead) => {
			const { id, failed, offer } = serverRowCopy(read);
			return [id?.replace("settings.mobile.servers.", ""), failed ?? false, offer];
		};
		const read = (phones: Extract<ServerPhonesRead, { kind: "read" }>["phones"]) =>
			said({ kind: "read", phones });
		const failed = (code: string) =>
			said({ kind: "failed", cause: { code, message: "" }, known: [] });
		expect(said({ kind: "reading", known: [] })).toEqual(["reading", false, undefined]);
		expect(read({ state: "needs_update" })).toEqual(["needsUpdate", false, "showInBackends"]);
		expect(read({ state: "pairs_in_its_app" })).toEqual(["pairsInItsApp", false, undefined]);
		expect(read({ state: "off" })).toEqual(["noPhones", false, "pair"]);
		expect(read({ state: "on", devices: [] })).toEqual(["noPhones", false, "pair"]);
		expect(read({ state: "on", devices: [phone] })).toEqual([undefined, false, "pair"]);
		expect(failed("backend_transport_ssh_failed")).toEqual(["unreachable", true, "retry"]);
		expect(failed("backend_transport_host_key_not_pinned")).toEqual([
			"settings.backends.next.notPinned",
			true,
			"showInBackends",
		]);
		// Settings → Backends knows why it doesn't answer.
		const whileGone = (code: string) =>
			serverRowCopy({ kind: "failed", cause: { code, message: "" }, known: [] }, true);
		expect(whileGone("backend_transport_ssh_failed")).toEqual({
			id: "settings.backends.host.gone",
			failed: true,
			offer: "showInBackends",
		});
		// What it said doesn't explain these.
		for (const code of ["backend_transport_timeout", "phone_hub_identity_broken"])
			expect(whileGone(code)).toEqual(
				serverRowCopy({ kind: "failed", cause: { code, message: "" }, known: [] }),
			);
		// One that answers is there, whatever was said of it before.
		expect(serverRowCopy({ kind: "read", phones: { state: "off" } }, true).offer).toBe("pair");
		expect(failed("phone_hub_home_unknown")).toEqual(["appTooOld", true, undefined]);
		// It answered, so it is not said to be out of reach.
		expect(failed("phone_hub_identity_broken")).toEqual(["readFailed", true, "retry"]);
	});
});

describe("the servers to ask when a phone is removed from this computer", () => {
	const here = { device_id: "here-1", label: "Pixel" };
	const saying = { ...here, held_hosts: [{ box_id: "h1", device_id: "there-1" }] };
	const there = (device_id: string, known_as?: string) => ({
		device_id,
		label: "Pixel",
		...(known_as && { known_as: { computer: "SHA256:a", device_id: known_as } }),
	});
	const on = (...devices: ReturnType<typeof there>[]): ServerPhonesRead => ({
		kind: "read",
		phones: { state: "on", devices },
	});
	const box = { profileId: "box", name: "Build box", hostId: "h1" };
	const asked = (phone: typeof here, read: ServerPhonesRead) =>
		serversToAsk(phone, [{ server: box, read }]).map(({ profileId, name, ...why }) => {
			expect({ profileId, name }).toEqual({ profileId: "box", name: "Build box" });
			return why;
		});

	it("leave out one whose list, as read now, has no trace of it", () => {
		expect(asked(here, on(there("there-1", "here-2"), there("there-2")))).toEqual([]);
		expect(asked(saying, on())).toEqual([]);
		expect(asked(saying, { kind: "read", phones: { state: "off" } })).toEqual([]);
	});

	it("take in one whose backend is from before its list, which still removes a phone", () => {
		const older = { kind: "read", phones: { state: "needs_update" } } as const;
		expect(asked(here, older)).toEqual([{ holds: false }]);
		expect(asked(saying, older)).toEqual([{ holds: true, heldAs: "there-1" }]);
	});

	it("wait for one whose list names it, as this phone or as the phone says", () => {
		expect(asked(here, on(there("there-1", "here-1")))).toEqual([{ holds: true }]);
		expect(asked(saying, on(there("there-1", "here-0")))).toEqual([
			{ holds: true, heldAs: "there-1" },
		]);
	});

	it("take in one that wasn't read, and wait for it where something says so", () => {
		const away = { kind: "failed", cause: "away", known: [] } as const;
		for (const read of [away, { kind: "reading", known: [] } as const]) {
			expect(asked(here, read)).toEqual([{ holds: false }]);
			expect(asked(saying, read)).toEqual([{ holds: true, heldAs: "there-1" }]);
		}
		expect(asked(here, { ...away, known: [there("there-1", "here-1")] })).toEqual([
			{ holds: true },
		]);
	});

	it("go by no word about another server, or one named after no Host", () => {
		const away = { kind: "failed", cause: "away", known: [] } as const;
		const servers = [
			{ profileId: "gpu", name: "gpu", hostId: "h2" },
			{ profileId: "old", name: "old" },
		];
		expect(
			serversToAsk(
				saying,
				servers.map((server) => ({ server, read: away })),
			).map(({ holds }) => holds),
		).toEqual([false, false]);
	});
});

describe("a refused pairing", () => {
	it("is worded by its code, and any other in general", () => {
		const line = (cause: unknown) =>
			pairingRefusalLine(cause).replace("settings.mobile.servers.", "");
		expect(line({ code: "phone_hub_unsupported", message: "" })).toBe("needsUpdate");
		expect(line({ code: "phone_hub_home_used_by_app", message: "" })).toBe("pairsInItsApp");
		expect(line({ code: "host_hub_relay_unreachable", message: "" })).toBe("pair.noRelay");
		expect(line({ code: "toString", message: "" })).toBe("pair.failed");
		expect(line("plain text")).toBe("pair.failed");
	});

	it("keeps what the server said in the details", () => {
		expect(refusalDetails({ code: "backend_x", message: "No route" })).toBe(
			"No route (backend_x)",
		);
		expect(refusalDetails("plain text")).toBe("plain text");
	});
});

describe("which phone a phone on a server is", () => {
	const LAPTOP = "SHA256:laptop";
	const OVER_MS = 1_800_000_000_000;
	const box = { profileId: "box", name: "Build box", hostId: "h1" };
	const there = (over: Partial<PairedDevice> = {}): PairedDevice => ({
		device_id: "there-1",
		label: "Pixel",
		drawn: { by: LAPTOP, over_ms: OVER_MS },
		known_as: { computer: LAPTOP, device_id: "here-1" },
		...over,
	});
	const here = (over: Partial<PairedDevice> = {}) => ({
		certificate: LAPTOP,
		phones: [{ device_id: "here-1", label: "My Pixel", tells_held_hosts: true, ...over }],
	});
	const held = (box_id: string, device_id: string) => ({ held_hosts: [{ box_id, device_id }] });
	const says = (said_at_ms: number, not_held = ["h1"]) => ({ said_at_ms, not_held });

	it("is confirmed once both say the same, and not by one alone", () => {
		expect(phoneMatch(there(), box, here(held("h1", "there-1")))).toBe("confirmed");
		expect(phoneMatch(there(), box, here())).toBe("waiting");
		expect(phoneMatch(there(), box, here(held("h2", "there-1")))).toBe("waiting");
		// It said so before, and says nothing of that server now.
		const held_before = held("h1", "there-1").held_hosts;
		expect(phoneMatch(there(), box, here({ held_before }))).toBe("confirmed");
		// It names nobody, while a phone here says it's that one.
		const silent = there({ known_as: undefined });
		expect(phoneMatch(silent, box, here(held("h1", "there-1")))).toBe("notPairedHere");
	});

	it("goes by the server's record of who drew the code, whatever the phone says", () => {
		const drawn = { by: "SHA256:desktop", over_ms: OVER_MS };
		expect(phoneMatch(there({ drawn }), box, here(held("h1", "there-1")))).toBe("elsewhere");
		const known_as = { computer: "SHA256:desktop", device_id: "here-1" };
		expect(phoneMatch(there({ known_as }), box, here())).toBe("notPairedHere");
	});

	it("is denied by what the phone says once the code was over, and not by its silence", () => {
		const denied = { deniedBy: "My Pixel" };
		expect(phoneMatch(there(), box, here(says(OVER_MS + 1)))).toEqual(denied);
		expect(phoneMatch(there(), box, here(says(OVER_MS)))).toBe("waiting");
		expect(phoneMatch(there(), box, here(says(OVER_MS + 1, ["h2"])))).toBe("waiting");
		expect(phoneMatch(there(), box, here(says(OVER_MS + 1, [])))).toBe("waiting");
		// It's another one there, as after pairing again.
		const another = (at_ms: number) => here({ ...says(at_ms, []), ...held("h1", "there-2") });
		expect(phoneMatch(there(), box, another(OVER_MS + 1))).toEqual(denied);
		expect(phoneMatch(there(), box, another(OVER_MS))).toBe("waiting");
		const undated = there({ drawn: undefined });
		expect(phoneMatch(undated, box, here(says(OVER_MS + 1)))).toBe("waiting");
	});

	it("can't be told on a server that no phone knows by name", () => {
		const unnamed = { profileId: "box", name: "box" };
		expect(phoneMatch(there(), unnamed, here())).toBe("cantTell");
	});

	it("says that the app is too old only once the phone greeted without a word of it", () => {
		expect(phoneMatch(there(), box, here({ tells_held_hosts: undefined }))).toBe("waiting");
		const older = here({ tells_held_hosts: false });
		expect(phoneMatch(there(), box, older)).toBe("olderApp");
		// A list that fits always wins.
		const fits = here({ tells_held_hosts: false, ...held("h1", "there-1") });
		expect(phoneMatch(there(), box, fits)).toBe("confirmed");
	});

	it("has a sentence of its own for each reason", () => {
		expect(phoneMatchCopy("confirmed")).toBeUndefined();
		const reasons = ["waiting", "olderApp", "elsewhere", "notPairedHere", "cantTell"] as const;
		const ids = reasons.map((reason) => phoneMatchCopy(reason)?.id);
		const denied = phoneMatchCopy({ deniedBy: "My Pixel" });
		expect(denied?.values).toEqual({ phone: "My Pixel" });
		// Only this one may mean trouble.
		expect([denied?.attention, phoneMatchCopy("waiting")?.attention]).toEqual([true, undefined]);
		const all = [...ids, denied?.id].map((id) => t(id ?? "", denied?.values));
		expect(new Set(all).size).toBe(6);
		expect(all.filter((text) => text.startsWith("settings."))).toEqual([]);
	});

	const on = (...devices: PairedDevice[]) =>
		[{ server: box, read: { kind: "read", phones: { state: "on", devices } } }] as const;

	it("may change by itself only while the phone can still say it", () => {
		const fits = here(held("h1", "there-1"));
		expect(anyMayConfirm(on(there()), here())).toBe(true);
		expect(anyMayConfirm(on(there()), fits)).toBe(false);
		expect(anyMayConfirm(on(there({ known_as: undefined })), here())).toBe(false);
	});

	const nobody = new Set<string>();

	it("is named after a removal unless it's confirmed, whatever the reason", () => {
		const named = (device: PairedDevice, computer: ReturnType<typeof here>) =>
			unmatchedPhones(nobody, on(device), computer).length;
		expect(named(there(), here())).toBe(1);
		expect(named(there(), here(says(OVER_MS + 1)))).toBe(1);
		expect(named(there(), here({ tells_held_hosts: false }))).toBe(1);
		expect(named(there({ known_as: undefined }), here())).toBe(1);
		expect(named(there({ drawn: undefined, known_as: undefined }), here())).toBe(1);
		expect(named(there(), here(held("h1", "there-1")))).toBe(0);
		expect(named(there({ drawn: { by: "SHA256:desktop", over_ms: 1 } }), here())).toBe(0);
	});

	it("is not named while it goes with the one that was removed, and is if it stays", () => {
		const gone = { certificate: LAPTOP, phones: [] };
		const left = (leaving: ReadonlySet<string>, read: ServerPhonesRead, device = there()) =>
			unmatchedPhones(leaving, [{ server: box, read }], { ...gone, phones: [] }).length === 1
				? device.device_id
				: undefined;
		const list: ServerPhonesRead = on(there())[0].read;
		expect(left(new Set(["here-1"]), list)).toBeUndefined();
		// The server is asked again, so this is the list from before.
		expect(left(nobody, { kind: "reading", known: [there()] })).toBeUndefined();
		expect(left(nobody, list)).toBe("there-1");
		// It names that phone at another computer.
		const known_as = { computer: "SHA256:desktop", device_id: "here-1" };
		expect(unmatchedPhones(new Set(["here-1"]), on(there({ known_as })), gone)).toHaveLength(1);
	});

	it("is named also on a server that can't be reached now", () => {
		const read = { kind: "failed", cause: "away", known: [there()] } as const;
		expect(unmatchedPhones(nobody, [{ server: box, read }], here())).toEqual([
			{ server: box, phones: [there()] },
		]);
	});
});
