import { describe, expect, it } from "vitest";
import type { DureBackendProfileSummary } from "@/lib/ipc/dureBackendProfiles";
import type { SshHostConfig } from "@/types";
import {
	pairingRefusalLine,
	phoneServers,
	refusalDetails,
	SERVER_PHONES_SINCE,
	type ServerPhonesRead,
	serverRowCopy,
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
			{ profileId: "box", name: "Build box" },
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
