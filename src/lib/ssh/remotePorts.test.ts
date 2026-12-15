import { describe, expect, it } from "vitest";
import {
	failureWords,
	forwardedAddress,
	forwardedUrl,
	forwardMoved,
	parseRemotePortForward,
	parseRemotePortsReceipt,
	type RemotePortForwardV1,
	remotePortFailureKey,
	remotePortRows,
} from "./remotePorts";

const python = {
	port: 8000,
	addresses: ["0.0.0.0", "::"],
	forwardAddress: "127.0.0.1",
	process: { pid: 812, name: "python3" },
};
const vite = { port: 5173, addresses: ["::1"], forwardAddress: "::1" };

const forward = (
	remotePort: number,
	localPort: number,
	extra: Partial<RemotePortForwardV1> = {},
): RemotePortForwardV1 => ({
	hostId: "dev",
	remotePort,
	remoteAddress: "127.0.0.1",
	localPort,
	...extra,
});

describe("a Host's ports from the app", () => {
	it("reads the listing for the Host that was asked about", () => {
		expect(
			parseRemotePortsReceipt(
				{ schemaVersion: 1, hostId: "dev", ports: [python, vite] },
				"dev",
			),
		).toEqual({ schemaVersion: 1, hostId: "dev", ports: [python, vite] });
		expect(
			parseRemotePortsReceipt(
				{ schemaVersion: 1, hostId: "other", ports: [] },
				"dev",
			),
		).toBeUndefined();
	});

	it("refuses a listing with a port it cannot read", () => {
		for (const port of [
			{ ...python, port: 0 },
			{ ...python, port: 70_000 },
			{ ...python, forwardAddress: "" },
			{ ...python, process: { pid: "812", name: "python3" } },
			{ ...python, owner: "root" },
		]) {
			expect(
				parseRemotePortsReceipt(
					{ schemaVersion: 1, hostId: "dev", ports: [port] },
					"dev",
				),
			).toBeUndefined();
		}
	});

	it("reads a forward with or without the reason its last connection failed", () => {
		const failed = forward(3000, 3001, {
			failure: { code: "hmux_ssh_forward_unanswered", message: "nothing" },
		});
		expect(parseRemotePortForward(failed, "dev")).toEqual(failed);
		expect(parseRemotePortForward(forward(3000, 3000), "dev")).toEqual(
			forward(3000, 3000),
		);
		expect(parseRemotePortForward(forward(3000, 3000), "x")).toBeUndefined();
		expect(
			parseRemotePortForward({ ...forward(3000, 0) }, "dev"),
		).toBeUndefined();
	});
});

describe("a Host's Ports rows", () => {
	it("lists ports by number, each with its forward", () => {
		const rows = remotePortRows([python, vite], [forward(8000, 8000)]);
		expect(rows).toEqual([
			{ port: 5173, listening: true, forwardAddress: "::1" },
			{
				port: 8000,
				listening: true,
				forwardAddress: "127.0.0.1",
				processName: "python3",
				forward: forward(8000, 8000),
			},
		]);
	});

	it("keeps a forward whose server stopped listening", () => {
		expect(remotePortRows([], [forward(3000, 3001)])).toEqual([
			{
				port: 3000,
				listening: false,
				forwardAddress: "127.0.0.1",
				forward: forward(3000, 3001),
			},
		]);
	});

	it("opens a forward at its port on this computer", () => {
		expect(forwardedAddress(forward(3000, 3001))).toBe("localhost:3001");
		expect(forwardedUrl(forward(3000, 3001))).toBe("http://localhost:3001/");
		expect(forwardMoved(forward(3000, 3001))).toBe(true);
		expect(forwardMoved(forward(3000, 3000))).toBe(false);
	});

	it("shows a failure's words without the code in front", () => {
		expect(
			failureWords(
				"hmux_ssh_unreachable: could not reach 192.0.2.1:22 over SSH",
			),
		).toBe("could not reach 192.0.2.1:22 over SSH");
		expect(failureWords("Error: no route")).toBe("Error: no route");
	});

	it("words the refusals it knows and shows the app's words for the rest", () => {
		expect(remotePortFailureKey("hmux_ssh_forward_unanswered")).toBe(
			"ssh.ports.failure.unanswered",
		);
		expect(remotePortFailureKey("hmux_ssh_forward_prohibited")).toBe(
			"ssh.ports.failure.prohibited",
		);
		expect(remotePortFailureKey("hmux_ssh_unreachable")).toBe(
			"ssh.ports.failure.other",
		);
	});
});
