import { describe, expect, it } from "vitest";
import { t } from "@/lib/i18n";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import {
	failedJumpHostOf,
	parseFailedJumpHost,
} from "@/lib/ipc/dureBackendJumpHost";
import {
	buildErrorReportBundle,
	createErrorIncident,
} from "@/lib/platform/errorIncident";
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
			`the connection to the jump host ${NAME} was refused`,
			{ kind: "transport" },
			details,
		);

	it("tells which jump host stopped its route only to who asks for it", () => {
		const jumpHost = { name: NAME, failure: "refused" };
		const error = failed({ routeCode: "hmux_ssh_jump_host_failed", jumpHost });

		expect(error.message).toContain(t("settings.nav.servers"));
		expect(failedJumpHostOf(error)).toEqual(jumpHost);
		expect(error.details).toEqual({ routeCode: "hmux_ssh_jump_host_failed" });
		const elsewhere = {
			stored: { ...error, message: error.message },
			logged: classifyWebviewDiagnostic("error", "console", [error]),
			inACrashReport: buildErrorReportBundle(
				createErrorIncident({ boundary: "app", surface: "main", error }),
			),
		};
		for (const [where, told] of Object.entries(elsewhere))
			expect(JSON.stringify(told), where).not.toContain(NAME);
	});

	it("tells that it stopped on the way where nothing proves at which machine", () => {
		const error = failed({ routeCode: "hmux_ssh_route_unclear" });
		// Hmux's sentence lists the route's jump hosts.
		expect(error.message).not.toContain(NAME);
		const unclear = failedJumpHostOf(error);
		expect(unclear).toEqual({ failure: "unclear" });
		// Another window gets it the same way.
		expect(parseFailedJumpHost(unclear)).toEqual(unclear);
	});

	it("keeps every other detail as it is", () => {
		for (const details of [undefined, {}, { capability: "agent_manager.v1" }]) {
			const error = failed(details);
			expect(error.message).toContain("was refused");
			expect(error.details).toBe(details);
			expect(failedJumpHostOf(error)).toBeUndefined();
		}
		expect(failedJumpHostOf(undefined)).toBeUndefined();
	});
});
