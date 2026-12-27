import { describe, expect, it } from "vitest";
import type { DureBackendProfileSummary } from "@/lib/ipc/dureBackendProfiles";
import type { SshHostConfig } from "@/types";
import { t } from "@/lib/i18n";
import {
	answerRefusal,
	pairingRefusalLine,
	phoneServers,
	refusalDetails,
	SERVER_PHONES_SINCE,
	type ServerPhonesRead,
	serverRowCopy,
	serversToAsk,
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

describe("an answer that wasn't signed", () => {
	it("says where the person confirms the server", () => {
		const page = t("settings.nav.servers");
		const said = t("settings.mobile.answers.serverId", { server: "Build box", page });
		for (const code of ["backend_scope_mismatch", "server_id_shared"])
			expect(answerRefusal({ code, message: "" }, "Build box")).toBe(said);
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
