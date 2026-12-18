import { describe, expect, it } from "vitest";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import {
	failedJumpHostOf,
	parseFailedJumpHost,
} from "@/lib/ipc/dureBackendJumpHost";
import { classifyWebviewDiagnostic } from "@/lib/platform/webviewDiagnostics";

describe("parseFailedJumpHost", () => {
	it("reads the jump host and why the route did not get past it", () => {
		expect(
			parseFailedJumpHost({ name: "ops@bastion-2:2200", failure: "hostKey" }),
		).toEqual({ name: "ops@bastion-2:2200", failure: "hostKey" });
	});

	it("names the jump host of a failure it has no words for", () => {
		expect(
			parseFailedJumpHost({ name: "bastion", failure: "somethingNew" }),
		).toEqual({ name: "bastion", failure: "other" });
	});

	it("reads nothing that names no jump host", () => {
		for (const value of [
			undefined,
			null,
			"bastion",
			{},
			{ name: "bastion" },
			{ name: "", failure: "refused" },
			{ name: "b".repeat(513), failure: "refused" },
			{ name: 1, failure: "refused" },
		])
			expect(parseFailedJumpHost(value)).toBeUndefined();
	});
});

describe("a failed request", () => {
	const NAME = "bastion-2";
	const failed = (details?: Record<string, unknown>) =>
		new DureBackendRequestError(
			"backend_transport_ssh_route_failed",
			"The backend can't be reached",
			{ kind: "transport" },
			details,
		);

	it("tells which jump host stopped its route only to who asks for it", () => {
		const jumpHost = { name: NAME, failure: "refused" };
		const error = failed({ routeCode: "hmux_ssh_jump_host_failed", jumpHost });

		expect(failedJumpHostOf(error)).toEqual(jumpHost);
		// What is stored, sent to another window or logged of it.
		expect(error.details).toEqual({ routeCode: "hmux_ssh_jump_host_failed" });
		expect(JSON.stringify({ ...error })).not.toContain(NAME);
		expect(
			JSON.stringify(
				classifyWebviewDiagnostic("error", "console", ["request failed", error]),
			),
		).not.toContain(NAME);
	});

	it("tells that it stopped on the way where nothing proves at which machine", () => {
		const unclear = failedJumpHostOf(
			failed({ routeCode: "hmux_ssh_route_unclear" }),
		);
		expect(unclear).toEqual({ failure: "unclear" });
		// Another window gets it the same way.
		expect(parseFailedJumpHost(unclear)).toEqual(unclear);
	});

	it("keeps every other detail as it is", () => {
		for (const details of [undefined, {}, { capability: "agent_manager.v1" }]) {
			const error = failed(details);
			expect(error.details).toBe(details);
			expect(failedJumpHostOf(error)).toBeUndefined();
		}
		expect(failedJumpHostOf(undefined)).toBeUndefined();
	});
});
