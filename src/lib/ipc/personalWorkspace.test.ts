import { afterEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));

import { personalCalls, personalSpace, readPersonalStatus, turnPersonal } from "@/lib/ipc/personalWorkspace";

afterEach(() => mocks.invoke.mockReset());

/** This computer's backend, named as any other. */
const HERE = { profile: "local" };

describe("the personal workspace over the app's local link", () => {
	it("reads the backend's status: off, on and open, or on and not opened", () => {
		expect(readPersonalStatus({ schemaVersion: 1, personal: { on: false, features: [] } })).toEqual({
			offered: true,
			on: false,
		});
		expect(
			readPersonalStatus({ schemaVersion: 1, personal: { on: true, organizationId: "org-mine", person: "prn-me" } }),
		).toEqual({ offered: true, on: true, workspace: { organization: "org-mine", person: "prn-me" } });
		expect(readPersonalStatus({ schemaVersion: 1, personal: { on: true, unavailable: "disk full" } })).toEqual({
			offered: true,
			on: true,
			unavailable: true,
		});
		expect(readPersonalStatus({ schemaVersion: 1 })).toBeUndefined();
		expect(readPersonalStatus("nonsense")).toBeUndefined();
	});

	it("takes a backend from before it as having none, and one that can't say yet as not known", async () => {
		mocks.invoke.mockRejectedValueOnce({ code: "team_hosting_failed", because: "update" });
		expect(await personalSpace()).toEqual({ offered: false, on: false });
		mocks.invoke.mockRejectedValueOnce({ code: "team_unreachable" });
		expect(await personalSpace()).toBeUndefined();
		expect(mocks.invoke).toHaveBeenCalledWith("hub_personal", { backend: HERE, operation: "status", body: {} });
	});

	it("knows which backend it asked even before the personal space opens", async () => {
		mocks.invoke.mockRejectedValueOnce({ code: "team_unreachable" });
		expect(await turnPersonal(true)).toEqual({ taken: false, notice: { reason: "unavailable", profile: "local" } });
	});

	it("turns it, and tells why it wasn't turned", async () => {
		mocks.invoke.mockResolvedValueOnce({ schemaVersion: 1, personal: { on: true } });
		expect(await turnPersonal(true)).toEqual({ taken: true });
		expect(mocks.invoke).toHaveBeenLastCalledWith("hub_personal", { backend: HERE, operation: "switch", body: { on: true } });
		mocks.invoke.mockRejectedValueOnce({ code: "team_hosting_failed", because: "personal_switch_off" });
		expect(await turnPersonal(false)).toEqual({ taken: false, notice: { reason: "hosting.personal_switch_off" } });
	});

	it("passes each request on under its operation, a watch from now on without a cursor", async () => {
		mocks.invoke.mockResolvedValue({});
		await personalCalls.query({ read: "hello" });
		await personalCalls.command({ do: "mark_read", conversation: "cnv-ops", seq: 1 });
		await personalCalls.watch(undefined, 100);
		await personalCalls.watch("k1", 100);
		await personalCalls.agents({ agents: ["ag-lead"], principals: [] });
		expect(mocks.invoke.mock.calls).toEqual([
			["hub_personal", { backend: HERE, operation: "query", body: { query: { read: "hello" } } }],
			["hub_personal", { backend: HERE, operation: "command", body: { command: { do: "mark_read", conversation: "cnv-ops", seq: 1 } } }],
			["hub_personal", { backend: HERE, operation: "watch", body: { limit: 100 } }],
			["hub_personal", { backend: HERE, operation: "watch", body: { limit: 100, cursor: "k1" } }],
			["hub_personal", { backend: HERE, operation: "agents", body: { agents: ["ag-lead"], principals: [] } }],
		]);
	});
});
