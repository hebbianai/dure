import { describe, expect, it } from "vitest";
import {
	addressPort,
	failureWords,
	forwardedAddress,
	forwardedPageUrl,
	forwardedUrl,
	forwardMoved,
	ownForwardAddress,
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

describe("a page the Host's terminal names", () => {
	it("forwards only a port the Host user's own process listens on, or one forwarded already", () => {
		const debugger_ = forward(9229, 9229, { remoteAddress: "::1" });
		expect(ownForwardAddress(8000, [python, vite], [])).toBe("127.0.0.1");
		expect(ownForwardAddress(9229, [python], [debugger_])).toBe("::1");
		expect(ownForwardAddress(5432, [python, vite], [debugger_])).toBeUndefined();
	});

	it("reads the port an address names, or its scheme's own", () => {
		expect(addressPort("http://localhost:5173/")).toBe(5173);
		expect(addressPort("http://[::]:8000/docs")).toBe(8000);
		expect(addressPort("http://0.0.0.0/")).toBe(80);
		expect(addressPort("https://127.0.0.1/")).toBe(443);
		expect(addressPort("http://localhost:0/")).toBeUndefined();
		expect(addressPort("ftp://localhost:21/")).toBeUndefined();
		expect(addressPort("not an address")).toBeUndefined();
	});

	it("opens the same page at the forward's port here", () => {
		const moved = forward(5173, 5174);
		expect(forwardedPageUrl("http://0.0.0.0:5173/app/?q=1#top", moved)).toBe(
			"http://localhost:5174/app/?q=1#top",
		);
		expect(forwardedPageUrl("http://[::]:5173/", moved)).toBe(
			"http://localhost:5174/",
		);
		// A loopback name stays: a dev server or its certificate may name it.
		expect(forwardedPageUrl("https://[::1]:5173/", moved)).toBe(
			"https://[::1]:5174/",
		);
		expect(forwardedPageUrl("https://127.0.0.1:5173/", moved)).toBe(
			"https://127.0.0.1:5174/",
		);
		expect(forwardedPageUrl("http://app.localhost:5173/a", moved)).toBe(
			"http://app.localhost:5174/a",
		);
		expect(forwardedPageUrl("http://localhost/", forward(80, 8080))).toBe(
			"http://localhost:8080/",
		);
	});
});
