import { describe, expect, it } from "vitest";
import {
	failedJumpHostIn,
	parseFailedJumpHost,
} from "@/lib/ipc/dureBackendJumpHost";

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

describe("failedJumpHostIn", () => {
	it("names one only where the route did", () => {
		const jumpHost = { name: "bastion", failure: "refused" };
		expect(
			failedJumpHostIn({ routeCode: "hmux_ssh_jump_host_failed", jumpHost }),
		).toEqual(jumpHost);
		const unclear = failedJumpHostIn({ routeCode: "hmux_ssh_jump_host_unclear" });
		expect(unclear).toEqual({ failure: "unclear" });
		// Another window gets it the same way.
		expect(parseFailedJumpHost(unclear)).toEqual(unclear);
		for (const details of [undefined, {}, { routeCode: "hmux_ssh_unreachable" }])
			expect(failedJumpHostIn(details)).toBeUndefined();
	});
});
