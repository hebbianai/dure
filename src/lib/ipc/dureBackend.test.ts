import { describe, expect, it, vi } from "vitest";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import { t } from "@/lib/i18n";
import { DureAgentRunError } from "@/lib/ipc/dureAgentRun";
import {
	assertDureBackendRouteAuthority,
	createDureBackendRequester,
	DureBackendAuthorityFence,
	dureBackendInvokeFailure,
	dureBackendNotPinned,
	dureBackendReachFailure,
	dureBackendUnreachable,
	parseDureBackendEnvelope,
	resolveSelectedDureBackendRouteAuthority,
} from "@/lib/ipc/dureBackend";
import { dureBackendAnswers } from "@/lib/ipc/dureBackendAnswers";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";

function route(
	revision = `sha256:${"a".repeat(64)}`,
	generation = "generation-1",
): DureBackendRouteAuthorityV1 {
	return {
		schemaVersion: 1,
		profileId: "local",
		revision,
		backend: { id: "backend-local", generation },
		target: { source: "local", hostId: "local" },
	};
}

describe("parseDureBackendEnvelope", () => {
	it("accepts one generation-fenced structured result", () => {
		expect(
			parseDureBackendEnvelope({
				schemaVersion: 1,
				backendId: "backend-local",
				backendGeneration: "generation-1",
				routeAuthority: route(),
				result: { schemaVersion: 1, read: { type: "page" } },
			}),
		).toEqual({
			backend: { id: "backend-local", generation: "generation-1" },
			routeAuthority: route(),
			result: { schemaVersion: 1, read: { type: "page" } },
		});
	});

	it("rejects malformed or unversioned results", () => {
		expect(
			parseDureBackendEnvelope({
				schemaVersion: 1,
				backendId: "backend-local",
				backendGeneration: "generation-1",
				routeAuthority: route(),
				result: {},
			}),
		).toBeUndefined();
		expect(
			parseDureBackendEnvelope({
				schemaVersion: 2,
				backendId: "backend-local",
				backendGeneration: "generation-1",
				routeAuthority: route(),
				result: { schemaVersion: 1 },
			}),
		).toBeUndefined();
	});
});

describe("a request's answer", () => {
	it("is this window's proof that its profile's backend answers requests, and its failure is not", async () => {
		const since = Date.now() - 1;
		const request = createDureBackendRequester({
			profileId: "answers-requested",
			invokeCommand: vi
				.fn()
				.mockRejectedValueOnce({ code: "backend_reconcile_failed" })
				.mockResolvedValueOnce({
					schemaVersion: 1,
					backendId: "backend-local",
					backendGeneration: "generation-1",
					routeAuthority: { ...route(), profileId: "answers-requested" },
					result: {},
				})
				.mockResolvedValueOnce({
					schemaVersion: 1,
					backendId: "backend-local",
					backendGeneration: "generation-1",
					routeAuthority: { ...route(), profileId: "answers-requested" },
					result: { schemaVersion: 1 },
				}),
			invalidResponseCode: "invalid",
			invalidResponseMessage: "invalid",
			backendChangedCode: "changed",
			backendChangedMessage: "changed",
			requestFailedCode: "failed",
			requestFailedMessage: "failed",
		});
		const answered = () =>
			dureBackendAnswers.answeredSince("answers-requested", since);
		await expect(
			request("projects.list", { schemaVersion: 1 }),
		).rejects.toMatchObject({ code: "backend_reconcile_failed" });
		expect(answered()).toBe(false);
		// A malformed answer proves nothing.
		await expect(
			request("projects.list", { schemaVersion: 1 }),
		).rejects.toMatchObject({ code: "invalid" });
		expect(answered()).toBe(false);
		await request("projects.list", { schemaVersion: 1 });
		expect(answered()).toBe(true);
	});

	it("is not recorded by checking an envelope alone, as a subscription does", () => {
		const since = Date.now() - 1;
		expect(
			parseDureBackendEnvelope({
				schemaVersion: 1,
				backendId: "backend-local",
				backendGeneration: "generation-1",
				routeAuthority: { ...route(), profileId: "answers-subscribed" },
				result: { schemaVersion: 1 },
			}),
		).toBeDefined();
		expect(dureBackendAnswers.answeredSince("answers-subscribed", since)).toBe(
			false,
		);
	});
});

describe("DureBackendAuthorityFence", () => {
	it("orders concurrent selected snapshots without a second generation epoch", () => {
		const authority = new DureBackendAuthorityFence();
		const first = authority.begin();
		const concurrent = authority.begin();
		expect(authority.accept(first, route(undefined, "generation-1"))).toBe(
			true,
		);
		expect(
			authority.accept(
				concurrent,
				route(`sha256:${"b".repeat(64)}`, "generation-1"),
				"complete_snapshot",
			),
		).toBe(true);
		expect(authority.accept(concurrent, route(undefined, "generation-1"))).toBe(
			false,
		);
		expect(
			authority.accept(
				authority.begin(),
				route(`sha256:${"b".repeat(64)}`, "generation-1"),
			),
		).toBe(true);
	});

	it("keeps the later-started initial snapshot when responses finish B then A", async () => {
		let call = 0;
		let resolveA!: (value: unknown) => void;
		let resolveB!: (value: unknown) => void;
		const responseA = new Promise<unknown>((resolve) => {
			resolveA = resolve;
		});
		const responseB = new Promise<unknown>((resolve) => {
			resolveB = resolve;
		});
		const envelope = (generation: string) => ({
			schemaVersion: 1,
			backendId: "backend-local",
			backendGeneration: generation,
			routeAuthority: route(undefined, generation),
			result: { schemaVersion: 1 },
		});
		const request = createDureBackendRequester({
			invokeCommand: vi.fn(async () => (++call === 1 ? responseA : responseB)),
			invalidResponseCode: "invalid",
			invalidResponseMessage: "invalid",
			backendChangedCode: "changed",
			backendChangedMessage: "changed",
			requestFailedCode: "failed",
			requestFailedMessage: "failed",
		});
		const snapshot = () =>
			request(
				"projects.list",
				{ schemaVersion: 1 },
				{ kind: "complete_selected_snapshot" },
			);

		const startedA = snapshot();
		const startedB = snapshot();
		resolveB(envelope("generation-b"));
		await expect(startedB).resolves.toMatchObject({
			backend: { generation: "generation-b" },
		});
		resolveA(envelope("generation-a"));
		await expect(startedA).rejects.toMatchObject({
			code: "changed",
			failure: { kind: "authority_changed" },
		});
	});

	it("does not let an older initial snapshot replace a newer strict observation", async () => {
		let call = 0;
		let resolveSnapshotA!: (value: unknown) => void;
		const snapshotAResponse = new Promise<unknown>((resolve) => {
			resolveSnapshotA = resolve;
		});
		const envelope = (generation: string) => ({
			schemaVersion: 1,
			backendId: "backend-local",
			backendGeneration: generation,
			routeAuthority: route(undefined, generation),
			result: { schemaVersion: 1 },
		});
		const request = createDureBackendRequester({
			invokeCommand: vi.fn(async () => {
				call += 1;
				return call === 1 ? snapshotAResponse : envelope("generation-b");
			}),
			invalidResponseCode: "invalid",
			invalidResponseMessage: "invalid",
			backendChangedCode: "changed",
			backendChangedMessage: "changed",
			requestFailedCode: "failed",
			requestFailedMessage: "failed",
		});
		const snapshotA = request(
			"projects.list",
			{ schemaVersion: 1 },
			{ kind: "complete_selected_snapshot" },
		);
		await expect(
			request("projects.register", { schemaVersion: 1 }),
		).resolves.toMatchObject({ backend: { generation: "generation-b" } });

		resolveSnapshotA(envelope("generation-a"));
		await expect(snapshotA).rejects.toMatchObject({
			code: "changed",
			failure: { kind: "authority_changed" },
		});
	});

	it("takes an answer that a later request overtook when both name one route", async () => {
		const answers: ((value: unknown) => void)[] = [];
		const request = createDureBackendRequester({
			invokeCommand: vi.fn(
				() => new Promise<unknown>((resolve) => answers.push(resolve)),
			),
			invalidResponseCode: "invalid",
			invalidResponseMessage: "invalid",
			backendChangedCode: "changed",
			backendChangedMessage: "changed",
			requestFailedCode: "failed",
			requestFailedMessage: "failed",
		});
		const answer = {
			schemaVersion: 1,
			backendId: "backend-local",
			backendGeneration: "generation-1",
			routeAuthority: route(),
			result: { schemaVersion: 1 },
		};
		// As two conversations of one backend are read at once (#3632).
		const read = () =>
			request(
				"agent_conversation.read",
				{ schemaVersion: 1 },
				{ kind: "complete_selected_snapshot" },
			);
		const first = read();
		const second = read();

		answers[1]?.(answer);
		await expect(second).resolves.toMatchObject({ routeAuthority: route() });
		answers[0]?.(answer);
		await expect(first).resolves.toMatchObject({ routeAuthority: route() });
	});

	it("refuses an overtaken answer that names another route, and observes nothing from one it takes", () => {
		const authority = new DureBackendAuthorityFence();
		const current = route(undefined, "generation-2");
		const overtaken = authority.begin();
		const fromTheBackendBefore = authority.begin();
		expect(authority.accept(authority.begin(), current, "complete_snapshot")).toBe(
			true,
		);
		expect(authority.accept(overtaken, current)).toBe(true);
		expect(
			authority.accept(
				fromTheBackendBefore,
				route(undefined, "generation-1"),
				"complete_snapshot",
			),
		).toBe(false);
		expect(authority.currentRouteAuthority()).toEqual(current);
		// A later answer from another route is still judged against the newest.
		expect(
			authority.accept(authority.begin(), route(undefined, "generation-3")),
		).toBe(false);
	});
});

describe("Dure backend route IPC", () => {
	it("uses selected for inspection and exact authority for mutation", async () => {
		const invokeCommand = vi.fn(async () => ({
			schemaVersion: 1,
			backendId: "backend-local",
			backendGeneration: "generation-1",
			routeAuthority: route(),
			result: { schemaVersion: 1 },
		}));
		const request = createDureBackendRequester({
			profileId: "local",
			invokeCommand,
			invalidResponseCode: "invalid",
			invalidResponseMessage: "invalid",
			backendChangedCode: "changed",
			backendChangedMessage: "changed",
			requestFailedCode: "failed",
			requestFailedMessage: "failed",
		});

		await request(
			"agent_runtime.projection.inspect",
			{ schemaVersion: 1 },
			{ kind: "complete_selected_snapshot" },
		);
		await request(
			"agent_runtime.transition",
			{ schemaVersion: 1 },
			{ kind: "exact", authority: route() },
		);

		expect(invokeCommand).toHaveBeenNthCalledWith(1, "dure_backend_request", {
			route: { kind: "selected", profileId: "local" },
			operation: "agent_runtime.projection.inspect",
			body: { schemaVersion: 1 },
		});
		expect(invokeCommand).toHaveBeenNthCalledWith(2, "dure_backend_request", {
			route: { kind: "exact", authority: route() },
			operation: "agent_runtime.transition",
			body: { schemaVersion: 1 },
		});
	});

	it("does not reinterpret a newly resolved exact lease through the selected snapshot fence", async () => {
		let generation = "generation-1";
		const invokeCommand = vi.fn(async () => ({
			schemaVersion: 1,
			backendId: "backend-local",
			backendGeneration: generation,
			routeAuthority: route(undefined, generation),
			result: { schemaVersion: 1 },
		}));
		const request = createDureBackendRequester({
			profileId: "local",
			invokeCommand,
			invalidResponseCode: "invalid",
			invalidResponseMessage: "invalid",
			backendChangedCode: "changed",
			backendChangedMessage: "changed",
			requestFailedCode: "failed",
			requestFailedMessage: "failed",
		});

		await request(
			"projects.list",
			{ schemaVersion: 1 },
			{ kind: "complete_selected_snapshot" },
		);
		generation = "generation-2";
		await expect(
			request("projects.register", { schemaVersion: 1 }),
		).rejects.toMatchObject({
			code: "changed",
			failure: { kind: "authority_changed" },
		});
		await expect(
			request("projects.register", { schemaVersion: 1 }),
		).rejects.toMatchObject({
			code: "changed",
			failure: { kind: "authority_changed" },
		});
		await expect(
			request(
				"projects.register",
				{ schemaVersion: 1 },
				{ kind: "exact", authority: route(undefined, generation) },
			),
		).resolves.toMatchObject({ backend: { generation: "generation-2" } });
		await expect(
			request(
				"projects.list",
				{ schemaVersion: 1 },
				{ kind: "complete_selected_snapshot" },
			),
		).resolves.toMatchObject({ backend: { generation: "generation-2" } });
		await expect(
			request("projects.register", { schemaVersion: 1 }),
		).resolves.toMatchObject({ backend: { generation: "generation-2" } });
	});

	it("lets same-generation snapshots converge in request order", async () => {
		let call = 0;
		let resolveFirst!: (value: unknown) => void;
		let resolveSecond!: (value: unknown) => void;
		const first = new Promise<unknown>((resolve) => {
			resolveFirst = resolve;
		});
		const second = new Promise<unknown>((resolve) => {
			resolveSecond = resolve;
		});
		const envelope = (generation: string) => ({
			schemaVersion: 1,
			backendId: "backend-local",
			backendGeneration: generation,
			routeAuthority: route(undefined, generation),
			result: { schemaVersion: 1 },
		});
		const invokeCommand = vi.fn(async () => {
			call += 1;
			if (call === 1) return envelope("generation-1");
			return call === 2 ? first : second;
		});
		const request = createDureBackendRequester({
			profileId: "local",
			invokeCommand,
			invalidResponseCode: "invalid",
			invalidResponseMessage: "invalid",
			backendChangedCode: "changed",
			backendChangedMessage: "changed",
			requestFailedCode: "failed",
			requestFailedMessage: "failed",
		});
		const snapshot = () =>
			request(
				"projects.list",
				{ schemaVersion: 1 },
				{ kind: "complete_selected_snapshot" },
			);

		await snapshot();
		const firstReplacement = snapshot();
		const laterReplacement = snapshot();
		resolveFirst(envelope("generation-2"));
		await expect(firstReplacement).resolves.toMatchObject({
			backend: { generation: "generation-2" },
		});
		resolveSecond(envelope("generation-2"));
		await expect(laterReplacement).resolves.toMatchObject({
			backend: { generation: "generation-2" },
		});
	});

	it("asserts an exact route locally before remote work", async () => {
		const invokeCommand = vi.fn(async () => route());
		await expect(
			assertDureBackendRouteAuthority(route(), invokeCommand),
		).resolves.toEqual(route());
		expect(invokeCommand).toHaveBeenCalledWith("dure_backend_route_assert", {
			route: { kind: "exact", authority: route() },
		});
	});

	it("resolves one selected route into exact authority before work", async () => {
		const invokeCommand = vi.fn(async () => route());
		await expect(
			resolveSelectedDureBackendRouteAuthority("local", invokeCommand),
		).resolves.toEqual(route());
		expect(invokeCommand).toHaveBeenCalledWith("dure_backend_route_assert", {
			route: { kind: "selected", profileId: "local" },
		});
	});

	it("rejects a selected route response for a different profile", async () => {
		const invokeCommand = vi.fn(async () => ({
			...route(),
			profileId: "remote",
		}));
		await expect(
			resolveSelectedDureBackendRouteAuthority("local", invokeCommand),
		).rejects.toMatchObject({
			code: "backend_transport_authority_changed",
			failure: { kind: "authority_changed" },
		});
	});

	it("classifies a native route mismatch as authority replacement", () => {
		expect(
			dureBackendInvokeFailure(
				{
					code: "backend_transport_authority_changed",
					message: "changed",
				},
				"fallback",
				"fallback",
			).failure,
		).toEqual({ kind: "authority_changed" });
	});

	it("ends with a sentence when the app refuses the operation itself", () => {
		const refused = dureBackendInvokeFailure(
			{
				code: "backend_transport_operation_not_listed",
				message: "this version of the app does not send this operation",
			},
			"fallback",
			"fallback",
		);
		expect(refused.message).toBe(t("ipc.dureBackend.operationNotListed"));
		// Nothing was sent: the outcome is known, and trying again changes nothing.
		expect(refused.failure).toEqual({
			kind: "operation",
			disposition: "terminal",
		});
	});

	it("knows nothing was sent when the app refuses it from this window or on this route", () => {
		for (const code of [
			"backend_transport_operation_local_only",
			"backend_transport_operation_full_window_only",
		]) {
			expect(
				dureBackendInvokeFailure(
					{ code, message: code },
					"fallback",
					"fallback",
				).failure,
			).toEqual({ kind: "operation", disposition: "terminal" });
		}
	});

	it("rejects an exact request response from any other route revision", async () => {
		const requested = route();
		const invokeCommand = vi.fn(async () => ({
			schemaVersion: 1,
			backendId: "backend-local",
			backendGeneration: "generation-1",
			routeAuthority: route(`sha256:${"b".repeat(64)}`),
			result: { schemaVersion: 1 },
		}));
		const request = createDureBackendRequester({
			invokeCommand,
			invalidResponseCode: "invalid",
			invalidResponseMessage: "invalid",
			backendChangedCode: "changed",
			backendChangedMessage: "changed",
			requestFailedCode: "failed",
			requestFailedMessage: "failed",
		});

		await expect(
			request(
				"agent_runtime.transition",
				{ schemaVersion: 1 },
				{ kind: "exact", authority: requested },
			),
		).rejects.toMatchObject({
			code: "changed",
			failure: { kind: "authority_changed" },
		});
	});
});

it.each(["backend_transport_unavailable", "backend_transport_ssh_route_refused", "backend_transport_timeout"])(
	"keeps %s as a reach failure for callers without a status check",
	(code) => expect(dureBackendReachFailure({ code })).toBe("unreachable"),
);

describe("a profile that pins no host key", () => {
	const notPinned = {
		code: "backend_transport_host_key_not_pinned",
		message: "backend profile pins no host key",
	};

	it("is its own refusal, and to a request that needed the backend it can't be reached", () => {
		const error = dureBackendInvokeFailure(notPinned, "unused", "unused");
		expect(dureBackendNotPinned(error)).toBe(true);
		expect(dureBackendUnreachable(error)).toBe(false);
		expect(dureBackendReachFailure(notPinned)).toBe("unreachable");
		expect(
			dureBackendNotPinned(
				dureBackendInvokeFailure(
					{ code: "backend_transport_eof", message: "eof" },
					"unused",
					"unused",
				),
			),
		).toBe(false);
	});
});

describe("project root refusal copy", () => {
	it("points to the main window on Windows", () => {
		setDesktopPlatform("windows");
		const code = "backend_project_root_writable_by_others";
		expect(new DureAgentRunError(code, code).message).toBe(t("ipc.dureBackend.sharedProjectAdvice"));
	});
	it("names the account that can sign in, where the backend does", () => {
		setDesktopPlatform("windows");
		const code = "backend_project_root_writable_by_others";
		const named = t("ipc.dureBackend.sharedProjectAccount", { account: "second" });
		expect(named).toContain("second");
		const details = { otherAccount: "second" };
		expect(new DureAgentRunError(code, code, details).message).toBe(named);
		expect(dureBackendInvokeFailure({ code, message: code, details }, "unused", "unused").message).toBe(named);
	});
	it.each([
		[
			"backend_project_root_writable_by_others",
			"ipc.dureBackend.projectRootWritableByOthers",
		],
		["backend_project_root_unsafe", "ipc.dureBackend.projectRootUnsafe"],
	])("explains %s as a terminal refusal in the active locale", (code, key) => {
		const error = dureBackendInvokeFailure(
			{ code, message: code },
			"unused",
			"unused",
		);
		expect(error.code).toBe(code);
		expect(error.message).toBe(t(key));
		expect(error.failure).toEqual({
			kind: "operation",
			disposition: "terminal",
		});

		const runError = new DureAgentRunError(code, code);
		expect(runError.code).toBe(code);
		expect(runError.message).toBe(t(key));
	});
});

it("never displays an account ID as the name of an unfinished Antigravity login", () => {
	const refused = (accountName?: string) => dureBackendInvokeFailure({
		code: "antigravity_first_setup_open",
		message: "/private/other@example.com",
		details: { disposition: "terminal", accountName, accountId: "acc-work", unchanged: true },
	}, "fallback", "fallback").message;
	expect(refused("Work login")).toBe(t("ipc.dureRun.antigravityUnchanged", { account: "Work login" }));
	for (const name of [undefined, "acc-work", "/private/other@example.com"]) {
		expect(refused(name)).toBe(t("ipc.dureRun.antigravityUnchanged", {
			account: t("agents.account.unnamedLogin"),
		}));
	}
});

it("keeps only validated locations in a cloud task refusal", () => {
	const marker = "bird@example.com";
	const refusal = (findings: unknown) => dureBackendInvokeFailure({
		code: "cloud_task_private", message: marker, details: { disposition: "terminal", findings, note: marker },
	}, "transport", "common.failed");
	const email = { kind: "email", line: 1, value: marker };
	const error = refusal([email]);
	expect(error.message).not.toContain(marker);
	expect(JSON.stringify(error)).not.toContain(marker);
	expect(error.details?.findings).toEqual([{ kind: "email", line: 1 }]);
	expect(refusal([email, { kind: marker, line: 2 }]).details?.findings).toEqual([]);
	expect(refusal(Array(21).fill(email)).details?.findings).toEqual([]);
});
