import { afterEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));

import { personalCalls, personalSpace, readPersonalStatus } from "@/lib/ipc/personalWorkspace";

afterEach(() => mocks.invoke.mockReset());

/** This computer's backend, named as any other. */
const HERE = { profile: "local" };
const KEEPS = ["kept_notices.v1", "conversations.recent.v1"];

describe("the personal workspace over the app's local link", () => {
	it("opens a founded workspace regardless of the retired switch field", () => {
		for (const personal of [
			{ on: false, organizationId: "org-mine", person: "prn-me", features: KEEPS },
			{ on: true, organizationId: "org-mine", person: "prn-me", features: KEEPS },
			{ organizationId: "org-mine", person: "prn-me", features: KEEPS },
		]) {
			expect(readPersonalStatus({ schemaVersion: 1, personal })).toEqual({
				status: "open",
				workspace: { organization: "org-mine", person: "prn-me" },
			});
		}
	});

	it("distinguishes an uncreated kept workspace, an older backend, and an unreadable store", () => {
		expect(readPersonalStatus({ schemaVersion: 1, personal: { on: false, features: KEEPS } })).toEqual({
			status: "empty",
		});
		expect(readPersonalStatus({ schemaVersion: 1, personal: { features: KEEPS } })).toEqual({
			status: "empty",
		});
		// Older backend from before kept notices whose switch is off: no workspace, no error.
		expect(readPersonalStatus({ schemaVersion: 1, personal: { on: false, features: ["agents.v1"] } })).toEqual({
			status: "none",
		});
		expect(readPersonalStatus({ schemaVersion: 1, personal: { on: false } })).toEqual({
			status: "none",
		});
		expect(readPersonalStatus({ schemaVersion: 1, personal: { on: false, unavailable: "disk full", features: KEEPS } })).toEqual({
			status: "unavailable",
		});
		expect(readPersonalStatus({ schemaVersion: 1, personal: { on: true, unavailable: "disk full" } })).toEqual({
			status: "unavailable",
		});
		expect(readPersonalStatus({ schemaVersion: 1, personal: { on: true } })).toEqual({
			status: "unavailable",
		});
		expect(readPersonalStatus({ schemaVersion: 1 })).toBeUndefined();
		expect(readPersonalStatus("nonsense")).toBeUndefined();
	});

	it("takes a backend from before it as having none, and one that can't say yet as not known", async () => {
		mocks.invoke.mockRejectedValueOnce({ code: "team_hosting_failed", because: "update" });
		expect(await personalSpace()).toEqual({ status: "none" });
		mocks.invoke.mockRejectedValueOnce({ code: "team_unreachable" });
		expect(await personalSpace()).toBeUndefined();
		expect(mocks.invoke).toHaveBeenCalledWith("hub_personal", { backend: HERE, operation: "status", body: {} });
	});

	it("passes each request on under its operation, a watch from now on without a cursor", async () => {
		mocks.invoke.mockResolvedValue({});
		await personalCalls.query({ read: "hello" });
		await personalCalls.command({ do: "mark_read", conversation: "cnv-ops", seq: 1 });
		await personalCalls.watch(undefined, 100);
		await personalCalls.watch("k1", 100);
		expect(personalCalls).not.toHaveProperty("agents");
		expect(mocks.invoke.mock.calls).toEqual([
			["hub_personal", { backend: HERE, operation: "query", body: { query: { read: "hello" } } }],
			["hub_personal", { backend: HERE, operation: "command", body: { command: { do: "mark_read", conversation: "cnv-ops", seq: 1 } } }],
			["hub_personal", { backend: HERE, operation: "watch", body: { limit: 100 } }],
			["hub_personal", { backend: HERE, operation: "watch", body: { limit: 100, cursor: "k1" } }],
		]);
	});
});
