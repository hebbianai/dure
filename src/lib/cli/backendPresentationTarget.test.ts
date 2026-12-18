import { describe, expect, it } from "vitest";
import {
	parseBackendPresentationTarget,
	resolveBackendPresentationSshHost,
} from "@/lib/cli/backendPresentationTarget";
import type { SshHostConfig } from "@/types";

function fail(code: string, message: string): never {
	throw Object.assign(new Error(message), { code });
}

const host: SshHostConfig = {
	id: "registered-host",
	name: "Remote",
	host: "dev.example.test",
	port: 2222,
	user: "dev",
	auth: "auto",
};

describe("backend presentation target", () => {
	it("parses one normalized SSH execution target", () => {
		expect(
			parseBackendPresentationTarget(
				{
					source: "ssh",
					hostId: "remote-a",
					remote: { host: "dev.example.test", port: 2222, user: "dev" },
				},
				fail,
			),
		).toEqual({
			source: "ssh",
			hostId: "remote-a",
			remote: { host: "dev.example.test", port: 2222, user: "dev" },
		});
	});

	it("reads the registered Host the backend is linked to, only for an SSH target", () => {
		const target = {
			source: "ssh",
			hostId: "remote-a",
			appHostId: "ssh-V1StGXR8_Z5jdHi6B-myT",
			remote: { host: "dev.example.test", port: 2222, user: "dev" },
		};
		expect(parseBackendPresentationTarget(target, fail)).toEqual(target);
		for (const appHostId of ["", "--host", "ssh.abc", 7, null]) {
			expect(() =>
				parseBackendPresentationTarget({ ...target, appHostId }, fail),
			).toThrow("appHostId is invalid");
		}
		expect(() =>
			parseBackendPresentationTarget(
				{ source: "local", hostId: "local", appHostId: target.appHostId },
				fail,
			),
		).toThrow("backend source identity is inconsistent");
	});

	it("accepts an SSH user that starts with an underscore, as backend profiles do", () => {
		const target = {
			source: "ssh",
			hostId: "remote-a",
			remote: { host: "dev.example.test", port: 22, user: "_deploy" },
		};
		expect(parseBackendPresentationTarget(target, fail)).toEqual(target);
		expect(() =>
			parseBackendPresentationTarget(
				{ ...target, remote: { ...target.remote, user: "-oProxyCommand" } },
				fail,
			),
		).toThrow("remote.user is invalid");
	});

	it("uses an exact id only when its SSH coordinates still agree", () => {
		const target = {
			source: "ssh" as const,
			hostId: host.id,
			remote: { host: host.host, port: host.port, user: host.user },
		};
		expect(resolveBackendPresentationSshHost(target, [host], fail)).toBe(host);
		expect(() =>
			resolveBackendPresentationSshHost(
				{ ...target, remote: { ...target.remote, port: 22 } },
				[host],
				fail,
			),
		).toThrow(
			expect.objectContaining({ code: "client_backend_host_mismatch" }),
		);
	});

	it("places a linked backend on its own Host among those at its address", () => {
		const twin = { ...host, id: "registered-host-2" };
		const elsewhere = { ...host, id: "registered-host-3", port: 22 };
		const target = {
			source: "ssh" as const,
			hostId: "backend-profile-a",
			remote: { host: host.host, port: host.port, user: host.user },
		};
		const placed = (appHostId: string, hosts: SshHostConfig[]) =>
			resolveBackendPresentationSshHost({ ...target, appHostId }, hosts, fail);

		for (const linked of [host, twin]) {
			expect(placed(linked.id, [host, twin, elsewhere])).toBe(linked);
		}
		// The link outranks a Host that only has the profile's name.
		const named = { ...host, id: target.hostId };
		expect(placed(twin.id, [named, twin])).toBe(twin);
		// Its Host is gone, or has another address now: the address decides, as
		// without a link.
		expect(placed("registered-host-gone", [host, elsewhere])).toBe(host);
		expect(placed(elsewhere.id, [host, elsewhere])).toBe(host);
		expect(() => placed(elsewhere.id, [host, twin, elsewhere])).toThrow(
			expect.objectContaining({ code: "client_backend_host_ambiguous" }),
		);
	});

	it("maps a profile id to one unique registered host by coordinates", () => {
		const target = {
			source: "ssh" as const,
			hostId: "backend-profile-a",
			remote: { host: host.host, port: host.port, user: host.user },
		};
		expect(resolveBackendPresentationSshHost(target, [host], fail)).toBe(host);
		expect(() =>
			resolveBackendPresentationSshHost(
				target,
				[host, { ...host, id: "registered-host-2" }],
				fail,
			),
		).toThrow(
			expect.objectContaining({ code: "client_backend_host_ambiguous" }),
		);
	});
});
