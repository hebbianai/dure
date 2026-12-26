import { beforeEach, describe, expect, it, vi } from "vitest";
import {
	type BackendSignInState,
	canSignInDirectory,
	newAccountDirectory,
	runBackendSignIn,
} from "@/lib/agents/backendSignIn";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { createProviderSignInClient } from "@/lib/ipc/dureProviderSignIn";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const mocks = vi.hoisted(() => ({ register: vi.fn(), refresh: vi.fn() }));
vi.mock("@/lib/ipc/dureProviderCredentialProfile", () => ({
	registerDureProviderCredentialProfile: mocks.register,
}));
vi.mock("@/lib/agents/backendLoginRegistry", () => ({
	refreshBackendLogins: mocks.refresh,
}));

const ID = "0123456789abcdef0123456789abcdef";
const PAGE = "https://auth.example.com/device";
const authority = testDureBackendRouteAuthority("build-box", "g1", "build-box");
const OPERATION = "provider_credential_profile.sign_in.";

const signIn = (revision: number, fields: Record<string, unknown> = {}) => ({
	signInId: ID,
	providerId: "codex",
	profileDirectoryName: "codex-work",
	revision,
	stage: "starting",
	asksForCode: false,
	expiresAtMs: 1,
	...fields,
});
const waiting = (revision: number, fields = {}) =>
	signIn(revision, {
		stage: "waiting_for_person",
		url: PAGE,
		code: "ABCD-12345",
		...fields,
	});

type Reply = object | Error | Promise<object>;

/** A backend that answers each operation with the next of its replies. */
function backend(replies: Record<string, Reply[]>) {
	const requests: { operation: string; route: unknown; body: unknown }[] = [];
	const client = createProviderSignInClient(
		"build-box",
		"codex",
		async (_command, request) => {
			const operation = String(request.operation).replace(OPERATION, "");
			requests.push({ operation, route: request.route, body: request.body });
			const reply = await replies[operation]?.shift();
			if (!reply) throw new Error(`no reply left for ${operation}`);
			if (reply instanceof Error) throw reply;
			return {
				schemaVersion: 1,
				backendId: authority.backend.id,
				backendGeneration: authority.backend.generation,
				routeAuthority: authority,
				result: { schemaVersion: 1, signIn: reply },
			};
		},
	);
	return { client, requests, operations: () => requests.map((r) => r.operation) };
}

function follow(
	client: ReturnType<typeof backend>["client"],
	target: { directory?: string; again?: boolean } = {},
) {
	const states: BackendSignInState[] = [];
	const run = runBackendSignIn(
		{ profileId: "build-box", provider: "codex", again: false, ...target },
		(state) => states.push(state),
		client,
	);
	return { run, states, last: () => states[states.length - 1] };
}

const unreachable = () =>
	new DureBackendRequestError("backend_transport_unavailable", "no answer", {
		kind: "transport",
	});

beforeEach(() => {
	vi.clearAllMocks();
	mocks.register.mockResolvedValue({});
	mocks.refresh.mockResolvedValue(undefined);
});

describe("a sign-in on a remote backend", () => {
	it("shows the page and code, then registers the folder and reads the backend's list", async () => {
		const { client, requests } = backend({
			start: [signIn(1)],
			read: [waiting(2), signIn(3, { stage: "signed_in" })],
		});
		const { states, last } = follow(client, { directory: "codex-work" });
		await vi.waitFor(() => expect(last()?.kind).toBe("done"));
		expect(states).toContainEqual(
			expect.objectContaining({ kind: "waiting", url: PAGE, code: "ABCD-12345" }),
		);
		// The page is gone while the account is added.
		expect(states.slice(-2)).toEqual([
			{ kind: "finishing" },
			{ kind: "done", name: "work" },
		]);
		expect(requests[0].body).toEqual({
			schemaVersion: 1,
			providerId: "codex",
			profileDirectoryName: "codex-work",
		});
		expect(requests[1].body).toMatchObject({ signInId: ID, afterRevision: 1 });
		expect(mocks.register).toHaveBeenCalledExactlyOnceWith(
			{
				providerId: "codex",
				referenceId: "codex-work",
				profileDirectoryName: "codex-work",
			},
			{ profileId: "build-box", routeAuthority: authority },
		);
		expect(mocks.refresh).toHaveBeenCalledExactlyOnceWith("build-box", "codex");
	});

	it("registers an account signed in again under the ID it has", async () => {
		const { client } = backend({
			start: [signIn(1, { registeredAs: "acc-1" })],
			read: [signIn(2, { stage: "signed_in", registeredAs: "acc-1" })],
		});
		const { last } = follow(client, { directory: "codex-work", again: true });
		await vi.waitFor(() => expect(last()?.kind).toBe("done"));
		expect(mocks.register.mock.calls[0][0]).toMatchObject({
			referenceId: "acc-1",
		});
	});

	it("never adds an account over one the backend already has", async () => {
		const { client, operations } = backend({
			start: [signIn(1, { registeredAs: "codex-work" })],
			cancel: [signIn(2, { stage: "failed" })],
		});
		const { last } = follow(client, { directory: "codex-work" });
		await vi.waitFor(() =>
			expect(last()).toMatchObject({ kind: "failed", reason: "name_taken" }),
		);
		expect(operations()).toEqual(["start", "cancel"]);
		expect(mocks.register).not.toHaveBeenCalled();
	});

	it("cancels on the backend, also when the start has not answered yet", async () => {
		let answer: (value: object) => void = () => {};
		const { client, requests, operations } = backend({
			start: [new Promise<object>((resolve) => { answer = resolve; })],
			cancel: [signIn(2, { stage: "failed" })],
		});
		const { run, states } = follow(client);
		await vi.waitFor(() => expect(operations()).toEqual(["start"]));
		run.cancel();
		answer(signIn(1));
		await vi.waitFor(() => expect(operations()).toEqual(["start", "cancel"]));
		expect(requests[1].body).toMatchObject({ signInId: ID });
		expect(states).toEqual([{ kind: "starting" }]);
	});

	it("starts the next one only after the one before is canceled", async () => {
		let canceled: (value: object) => void = () => {};
		const first = backend({
			start: [waiting(1)],
			read: [new Promise<object>(() => {})],
			cancel: [new Promise<object>((resolve) => { canceled = resolve; })],
		});
		const before = follow(first.client, { directory: "codex-work", again: true });
		await vi.waitFor(() => expect(before.last()?.kind).toBe("waiting"));
		before.run.cancel();
		const second = backend({
			start: [waiting(1)],
			read: [new Promise<object>(() => {})],
		});
		const after = follow(second.client, { directory: "codex-work", again: true });
		await vi.waitFor(() => expect(first.operations()).toContain("cancel"));
		expect(second.operations()).toEqual([]);
		canceled(signIn(2, { stage: "failed" }));
		await vi.waitFor(() => expect(after.last()?.kind).toBe("waiting"));
		// Leaves nothing for the next test to wait on.
		expect(second.operations()).toEqual(["start", "read"]);
	});

	it("doesn't wait for another server's cancel", async () => {
		const first = backend({
			start: [waiting(1)],
			read: [new Promise<object>(() => {})],
			cancel: [new Promise<object>(() => {})],
		});
		const states: BackendSignInState[] = [];
		const stuck = runBackendSignIn(
			{ profileId: "gone-box", provider: "codex", again: false },
			(state) => states.push(state),
			first.client,
		);
		await vi.waitFor(() => expect(first.operations()).toEqual(["start", "read"]));
		stuck.cancel();
		const second = backend({
			start: [waiting(1)],
			read: [new Promise<object>(() => {})],
		});
		const { last } = follow(second.client);
		await vi.waitFor(() => expect(last()?.kind).toBe("waiting"));
	});

	it("adds no account when it was canceled as the provider signed in", async () => {
		let read: (value: object) => void = () => {};
		const { client, operations } = backend({
			start: [waiting(1)],
			read: [new Promise<object>((resolve) => { read = resolve; })],
			cancel: [signIn(2, { stage: "signed_in" })],
		});
		const { run, last } = follow(client);
		await vi.waitFor(() => expect(operations()).toEqual(["start", "read"]));
		run.cancel();
		read(signIn(2, { stage: "signed_in" }));
		await vi.waitFor(() => expect(operations()).toContain("cancel"));
		await new Promise((resolve) => setTimeout(resolve, 0));
		expect(mocks.register).not.toHaveBeenCalled();
		expect(last()?.kind).toBe("waiting");
	});

	it("reports an account that was already being added when it closed", async () => {
		let registered: (value: object) => void = () => {};
		mocks.register.mockReturnValue(
			new Promise<object>((resolve) => { registered = resolve; }),
		);
		const { client } = backend({
			start: [signIn(1)],
			read: [signIn(2, { stage: "signed_in" })],
		});
		const { run, last } = follow(client);
		await vi.waitFor(() => expect(last()?.kind).toBe("finishing"));
		run.cancel();
		registered({});
		await vi.waitFor(() => expect(last()?.kind).toBe("done"));
	});

	it("says so when it signed in but the account wasn't added", async () => {
		mocks.register.mockRejectedValue(
			new DureBackendRequestError("credential_refused", "no", {
				kind: "operation",
				disposition: "terminal",
			} as never),
		);
		const { client } = backend({
			start: [signIn(1)],
			read: [signIn(2, { stage: "signed_in" })],
		});
		const { last } = follow(client);
		await vi.waitFor(() =>
			expect(last()).toMatchObject({ kind: "failed", reason: "not_added" }),
		);
		expect(mocks.refresh).not.toHaveBeenCalled();
	});

	it("sends back the code the page shows and keeps the provider's word on it", async () => {
		let read: (value: object) => void = () => {};
		const { client, requests } = backend({
			start: [waiting(1, { code: undefined, asksForCode: true })],
			read: [
				new Promise<object>((resolve) => { read = resolve; }),
				new Promise<object>(() => {}),
			],
			answer: [
				waiting(3, { code: undefined, asksForCode: true, notice: "Invalid code" }),
			],
		});
		const { run, last } = follow(client);
		await vi.waitFor(() => expect(last()?.kind).toBe("waiting"));
		await run.answer("code#state");
		expect(requests.find((r) => r.operation === "answer")?.body).toMatchObject({
			signInId: ID,
			answer: "code#state",
		});
		expect(last()).toMatchObject({ notice: "Invalid code" });
		// A read answered before the code was sent comes back later.
		read(waiting(2, { code: undefined, asksForCode: true }));
		await Promise.resolve();
		expect(last()).toMatchObject({ notice: "Invalid code" });
	});

	it.each([
		["provider_sign_in_expired", "expired"],
		["provider_sign_in_canceled", "canceled"],
		["provider_sign_in_abandoned", "abandoned"],
		["provider_executable_not_found", "cli_missing"],
		["provider_sign_in_refused", "refused"],
	])("reads %s as %s and keeps the backend's words", async (code, reason) => {
		const { client } = backend({
			start: [signIn(1)],
			read: [signIn(2, { stage: "failed", failure: { code, message: "Its words" } })],
		});
		const { last } = follow(client);
		await vi.waitFor(() =>
			expect(last()).toEqual({
				kind: "failed",
				reason,
				detail: `${code}: Its words`,
				directory: "codex-work",
			}),
		);
	});

	it("says a backend that gives no answer can't be reached, and one without sign-ins needs an update", async () => {
		const late = new DureBackendRequestError("backend_transport_timeout", "late", { kind: "transport" });
		const delayed = follow(backend({ start: [late] }).client);
		await vi.waitFor(() => expect(delayed.last()).toMatchObject({ reason: "refused", detail: "backend_transport_timeout: late" }));
		const gone = follow(backend({ start: [unreachable()] }).client);
		await vi.waitFor(() =>
			expect(gone.last()).toMatchObject({ reason: "unreachable" }),
		);
		const replaced = follow(
			backend({
				start: [
					new DureBackendRequestError(
						"backend_transport_generation_mismatch",
						"replaced",
						{ kind: "transport" },
					),
				],
			}).client,
		);
		await vi.waitFor(() =>
			expect(replaced.last()).toMatchObject({ reason: "restarted" }),
		);
		const old = follow(
			backend({
				start: [
					new DureBackendRequestError(
						"backend_transport_capability_missing",
						"missing",
						{ kind: "transport" },
						{ capability: "provider_credential_profile.sign_in.v1" },
					),
				],
			}).client,
		);
		await vi.waitFor(() =>
			expect(old.last()).toMatchObject({ reason: "outdated" }),
		);
	});

	it("reads again after a request that got no answer", async () => {
		vi.useFakeTimers();
		try {
			const { client } = backend({
				start: [signIn(1)],
				read: [unreachable(), waiting(2), new Promise<object>(() => {})],
			});
			const { last } = follow(client);
			await vi.advanceTimersByTimeAsync(1_000);
			expect(last()?.kind).toBe("waiting");
		} finally {
			vi.useRealTimers();
		}
	});
});

describe("the folder of a new account", () => {
	const accounts = [
		{ id: "codex-work", name: "Team" },
		{ id: "acc-1", name: "home" },
	];
	it.each([
		["", {}],
		[" Side ", { directory: "codex-side" }],
		["two words", { problem: "invalid" }],
		["work", { problem: "taken" }],
		["team", { problem: "taken" }],
		["HOME", { problem: "taken" }],
	])("from %j is %j", (typed, expected) => {
		expect(newAccountDirectory("codex", typed, accounts)).toEqual(expected);
	});

	it("is signed in again only under a name the backend takes", () => {
		expect(canSignInDirectory("codex", "codex-work")).toBe(true);
		expect(canSignInDirectory("codex", "codex-Work")).toBe(false);
		expect(canSignInDirectory("codex", "claude-work")).toBe(false);
		expect(canSignInDirectory("codex", undefined)).toBe(false);
	});
});
