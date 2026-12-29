// @vitest-environment jsdom
import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
	type BackendLaunchFeatureState,
	backendLaunchFeatureState,
	backendLaunchPermissionState,
	hostLaunchFeatureLine,
	useBackendLaunchFeature,
	useBackendLaunchPermission,
	writeRefusal,
} from "@/lib/settings/backendLaunchFeatures";
import type { ProviderLaunchDefaultsDocumentV1 } from "@/lib/settings/providerLaunchDefaultsContract";
import { CODE_MODE_FEATURE } from "@/lib/settings/providerLaunchFeatures";
import { useStore } from "@/store";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));

const fingerprint = (revision: number) =>
	`sha256:${String(revision % 10).repeat(64)}`;
const backend = { id: "box-backend", generation: "generation-1" };

afterEach(() => {
	mocks.invoke.mockReset();
});

interface Request {
	route: {
		kind: string;
		profileId?: string;
		authority?: { profileId: string };
	};
	operation: string;
	body: Record<string, unknown>;
}

/** A backend reached through `profileId` that keeps one launch defaults
 * document, answers in version 1 alone when `predatesFeatures`, and records
 * every request. */
function fakeBackend(
	profileId: string,
	stored: ProviderLaunchDefaultsDocumentV1,
	{
		predatesFeatures = false,
		refusePut = false,
		loseAnswer = false,
		holdPut,
	}: {
		predatesFeatures?: boolean;
		refusePut?: boolean;
		/** The put commits, and its answer never arrives. */
		loseAnswer?: boolean;
		/** The put waits for this before it commits. */
		holdPut?: Promise<void>;
	} = {},
) {
	// No two backends share a generation.
	const generation = `generation-${profileId}`;
	const requests: Request[] = [];
	let document = stored;
	/** The next read waits for this before it answers. */
	let readGate: Promise<void> | undefined;
	const route = testDureBackendRouteAuthority(
		backend.id,
		generation,
		profileId,
	);
	const envelope = (result: Record<string, unknown>) => ({
		schemaVersion: 1,
		backendId: backend.id,
		backendGeneration: generation,
		routeAuthority: route,
		result,
	});
	mocks.invoke.mockImplementation(async (command: string, args: Request) => {
		if (command === "dure_backend_route_assert") return route;
		requests.push(args);
		if (predatesFeatures && args.body.schemaVersion === 2) {
			throw {
				code: "backend_transport_capability_missing",
				details: { capability: "provider_launch_defaults.features.v1" },
			};
		}
		if (args.operation === "provider_launch_defaults.get") {
			const gate = readGate;
			readGate = undefined;
			await gate;
			return envelope({ schemaVersion: 1, document });
		}
		if (refusePut) throw { code: "backend_transport_ssh_failed" };
		await holdPut;
		const defaults = args.body
			.defaults as ProviderLaunchDefaultsDocumentV1["defaults"];
		const revision = document.revision + 1;
		document = {
			schemaVersion: Object.values(defaults).some((entry) => entry.features)
				? 2
				: 1,
			revision,
			defaults,
			fingerprint: fingerprint(revision),
		};
		if (loseAnswer) throw { code: "backend_transport_ssh_failed" };
		return envelope({
			schemaVersion: 1,
			receipt: {
				schemaVersion: args.body.schemaVersion,
				idempotencyKey: args.body.idempotencyKey,
				expectedRevision: args.body.expectedRevision,
				disposition: "updated",
				document,
				updatedAtMs: 10,
			},
		});
	});
	return {
		requests,
		document: () => document,
		holdNextRead: (gate: Promise<void>) => {
			readGate = gate;
		},
		profileOf: (request: Request) =>
			request.route.profileId ?? request.route.authority?.profileId,
	};
}

const permissionsOnly: ProviderLaunchDefaultsDocumentV1 = {
	schemaVersion: 1,
	revision: 3,
	defaults: {
		codex: { permissionMode: "bypass_approvals" },
		claude: { permissionMode: "bypass_approvals" },
	},
	fingerprint: fingerprint(3),
};

describe("one backend reached through two profiles", () => {
	it("shows a change made through one in the other at once", async () => {
		fakeBackend("twin-box", { ...permissionsOnly });
		const first = renderHook(() =>
			useBackendLaunchFeature("twin-a", "claude", CODE_MODE_FEATURE),
		);
		const second = renderHook(() =>
			useBackendLaunchFeature("twin-b", "claude", CODE_MODE_FEATURE),
		);
		await waitFor(() => {
			expect(first.result.current.state).toBe("off");
			expect(second.result.current.state).toBe("off");
		});

		await act(() => first.result.current.set(true));
		expect(first.result.current.state).toBe("on");
		expect(second.result.current.state).toBe("on");
		await act(() => second.result.current.set(false));
		expect(first.result.current.state).toBe("off");
		expect(second.result.current.state).toBe("off");
	});
});

describe("a read still out while the other profile's change is made", () => {
	it("brings nothing old back when it lands", async () => {
		const box = fakeBackend("late-box", { ...permissionsOnly });
		const first = renderHook(() =>
			useBackendLaunchFeature("late-a", "claude", CODE_MODE_FEATURE),
		);
		await waitFor(() => expect(first.result.current.state).toBe("off"));
		// The other row's first read answers with what was there before.
		const before = box.document();
		let answer = () => {};
		const held = new Promise<void>((resolve) => {
			answer = resolve;
		});
		const respond = mocks.invoke.getMockImplementation()!;
		let holding = true;
		mocks.invoke.mockImplementation(async (command: string, args: Request) => {
			if (!holding || args.operation !== "provider_launch_defaults.get")
				return respond(command, args);
			holding = false;
			const old = await respond(command, args);
			await held;
			return { ...old, result: { ...old.result, document: before } };
		});
		const second = renderHook(() =>
			useBackendLaunchFeature("late-b", "claude", CODE_MODE_FEATURE),
		);
		expect(second.result.current.state).toBe("reading");
		await act(() => first.result.current.set(true));
		expect(first.result.current.state).toBe("on");

		await act(async () => answer());
		await waitFor(() => expect(second.result.current.state).toBe("on"));
		expect(first.result.current.state).toBe("on");
	});
});

describe("where a launch feature stands on a backend", () => {
	const projection = (
		features: string[] | undefined,
		readerVersion: 1 | 2 = 2,
	) => ({
		backend,
		readerVersion,
		document: {
			...permissionsOnly,
			defaults: {
				claude: {
					permissionMode: "require_approvals" as const,
					...(features ? { features } : {}),
				},
			},
		},
	});

	it("reads on and off from the backend's own document", () => {
		const read = (features?: string[]) =>
			backendLaunchFeatureState(
				{ projection: projection(features), failed: false },
				"claude",
				CODE_MODE_FEATURE,
			);
		expect(read([CODE_MODE_FEATURE])).toBe("on");
		expect(read()).toBe("off");
		expect(
			backendLaunchFeatureState(
				{
					projection: projection([CODE_MODE_FEATURE]),
					failed: false,
				},
				"codex",
				CODE_MODE_FEATURE,
			),
		).toBe("off");
	});

	it("is unsupported on a backend that predates launch features", () => {
		expect(
			backendLaunchFeatureState(
				{ projection: projection(undefined, 1), failed: false },
				"claude",
				CODE_MODE_FEATURE,
			),
		).toBe("unsupported");
	});

	it("keeps the last read through a failed one, and is unreadable only without one", () => {
		expect(
			backendLaunchFeatureState(undefined, "claude", CODE_MODE_FEATURE),
		).toBe("reading");
		expect(
			backendLaunchFeatureState({ failed: true }, "claude", CODE_MODE_FEATURE),
		).toBe("unreadable");
		expect(
			backendLaunchFeatureState(
				{
					projection: projection([CODE_MODE_FEATURE]),
					failed: true,
				},
				"claude",
				CODE_MODE_FEATURE,
			),
		).toBe("on");
	});
});

describe("why a backend didn't take a change", () => {
	it("names what the person can act on", () => {
		const cases: [unknown, ReturnType<typeof writeRefusal>][] = [
			[{ code: "provider_launch_defaults_transport_failed" }, "unreachable"],
			[{ code: "backend_transport_ssh_failed" }, "unreachable"],
			[{ code: "provider_launch_defaults_backend_changed" }, "changed"],
			[{ code: "backend_transport_authority_changed" }, "changed"],
			[{ code: "provider_launch_defaults_revision_conflict" }, "conflict"],
			[{ code: "provider_launch_features_unsupported" }, "unsupported"],
			[{ code: "provider_launch_defaults_feature_unsupported" }, "unsupported"],
			[{ code: "provider_launch_defaults_request_invalid" }, "other"],
			[new Error("no code"), "other"],
			[null, "other"],
		];
		for (const [error, why] of cases) {
			expect(writeRefusal(error), JSON.stringify(error)).toBe(why);
		}
	});
});

describe("the New agent dialog's line for a Host's backend", () => {
	it("names the Host's setting when it is on there, or when it is on here", () => {
		const cases: [
			boolean,
			BackendLaunchFeatureState,
			ReturnType<typeof hostLaunchFeatureLine>,
		][] = [
			[false, "on", "on"],
			[true, "on", "on"],
			[true, "off", "off"],
			[true, "unsupported", "unsupported"],
			[true, "unreadable", "unknown"],
			[true, "reading", null],
			[false, "off", null],
			[false, "unsupported", null],
			[false, "unreadable", null],
			[false, "reading", null],
		];
		for (const [here, there, line] of cases) {
			expect(hostLaunchFeatureLine(here, there), `${here} ${there}`).toBe(line);
		}
	});
});

describe("a backend's launch feature, read and changed there", () => {
	it("turns Code Mode on in that backend's document alone and leaves this computer's projection", async () => {
		const fake = fakeBackend("build-box", permissionsOnly);
		const before = useStore.getState().providerLaunchDefaults;
		const { result } = renderHook(() =>
			useBackendLaunchFeature("build-box", "claude", CODE_MODE_FEATURE),
		);
		await waitFor(() => expect(result.current.state).toBe("off"));

		await act(() => result.current.set(true));

		expect(result.current).toMatchObject({ state: "on" });
		expect(result.current.writeFailure).toBeUndefined();
		const put = fake.requests.find(
			({ operation }) => operation === "provider_launch_defaults.put",
		);
		expect(put && fake.profileOf(put)).toBe("build-box");
		expect(put?.route.kind).toBe("exact");
		// The backend's own permissions stay as it has them.
		expect(put?.body).toMatchObject({
			schemaVersion: 2,
			expectedRevision: 3,
			defaults: {
				codex: { permissionMode: "bypass_approvals" },
				claude: {
					permissionMode: "bypass_approvals",
					features: [CODE_MODE_FEATURE],
				},
			},
		});
		expect(
			fake.requests.every((request) => fake.profileOf(request) === "build-box"),
		).toBe(true);
		expect(useStore.getState().providerLaunchDefaults).toBe(before);

		await act(() => result.current.set(false));
		expect(result.current.state).toBe("off");
		expect(fake.document().defaults.claude).toEqual({
			permissionMode: "bypass_approvals",
		});
	});

	it("shares what it read between the places that show one backend", async () => {
		fakeBackend("shared-box", {
			...permissionsOnly,
			schemaVersion: 2,
			defaults: {
				claude: {
					permissionMode: "require_approvals",
					features: [CODE_MODE_FEATURE],
				},
			},
		});
		const settings = renderHook(() =>
			useBackendLaunchFeature("shared-box", "claude", CODE_MODE_FEATURE),
		);
		const dialog = renderHook(() =>
			useBackendLaunchFeature("shared-box", "claude", CODE_MODE_FEATURE),
		);
		await waitFor(() => expect(settings.result.current.state).toBe("on"));
		expect(dialog.result.current.state).toBe("on");

		await act(() => dialog.result.current.set(false));
		expect(settings.result.current.state).toBe("off");
	});

	it("is unsupported on a backend that predates launch features, and sends it nothing", async () => {
		const fake = fakeBackend("old-box", permissionsOnly, {
			predatesFeatures: true,
		});
		const { result } = renderHook(() =>
			useBackendLaunchFeature("old-box", "claude", CODE_MODE_FEATURE),
		);
		await waitFor(() => expect(result.current.state).toBe("unsupported"));
		expect(
			fake.requests.some(
				({ operation }) => operation === "provider_launch_defaults.put",
			),
		).toBe(false);
	});

	it("reads the backend again after a change it didn't take, and says so", async () => {
		const fake = fakeBackend("down-box", permissionsOnly, { refusePut: true });
		const { result } = renderHook(() =>
			useBackendLaunchFeature("down-box", "claude", CODE_MODE_FEATURE),
		);
		await waitFor(() => expect(result.current.state).toBe("off"));
		const reads = () =>
			fake.requests.filter(
				({ operation }) => operation === "provider_launch_defaults.get",
			).length;
		const readsBefore = reads();

		await act(() => result.current.set(true));

		expect(result.current).toMatchObject({
			state: "off",
			writeFailure: "unreachable",
		});
		expect(reads()).toBeGreaterThan(readsBefore + 1);
	});

	it("shows what a change whose answer was lost did, even with a read already out", async () => {
		const fake = fakeBackend("lost-box", permissionsOnly, { loseAnswer: true });
		const first = renderHook(() =>
			useBackendLaunchFeature("lost-box", "claude", CODE_MODE_FEATURE),
		);
		await waitFor(() => expect(first.result.current.state).toBe("off"));
		// A second view opens: its read is still out when the change fails.
		let release = () => {};
		fake.holdNextRead(
			new Promise<void>((resolve) => {
				release = resolve;
			}),
		);
		const second = renderHook(() =>
			useBackendLaunchFeature("lost-box", "claude", CODE_MODE_FEATURE),
		);
		// That read answers only once the change has failed.
		const answered = new Promise<void>((resolve) =>
			setTimeout(() => {
				release();
				resolve();
			}, 100),
		);

		await act(async () => {
			await second.result.current.set(true);
			await answered;
		});

		expect(fake.document().defaults.claude?.features).toEqual([
			CODE_MODE_FEATURE,
		]);
		expect(second.result.current.state).toBe("on");
		expect(second.result.current.writeFailure).toBeUndefined();
		expect(first.result.current.state).toBe("on");
	});

	it("keeps a change's progress and failure with its backend, not with the view", async () => {
		let release = () => {};
		const held = new Promise<void>((resolve) => {
			release = resolve;
		});
		fakeBackend("held-box", permissionsOnly, { holdPut: held });
		const { result, rerender } = renderHook(
			({ profileId }) =>
				useBackendLaunchFeature(profileId, "claude", CODE_MODE_FEATURE),
			{ initialProps: { profileId: "held-box" } },
		);
		await waitFor(() => expect(result.current.state).toBe("off"));
		let change: Promise<void> = Promise.resolve();
		act(() => {
			change = result.current.set(true);
		});
		await waitFor(() => expect(result.current.writing).toBe(true));

		// The view moves to another backend while the change is out.
		rerender({ profileId: "other-box" });
		expect(result.current.writing).toBe(false);
		expect(result.current.writeFailure).toBeUndefined();

		rerender({ profileId: "held-box" });
		expect(result.current.writing).toBe(true);
		await act(async () => {
			release();
			await change;
		});
		expect(result.current).toMatchObject({ state: "on", writing: false });
	});

	it("reads nothing without a profile", () => {
		const { result } = renderHook(() =>
			useBackendLaunchFeature(undefined, "claude", CODE_MODE_FEATURE),
		);
		expect(result.current.state).toBe("reading");
		expect(mocks.invoke).not.toHaveBeenCalled();
	});
});

describe("a remote backend's inherited launch permissions (#5222)", () => {
	it("resolves saved defaults and server fallback from the shared per-backend cache without extra reads", async () => {
		const fake = fakeBackend("perm-box", {
			schemaVersion: 1,
			revision: 1,
			defaults: {
				claude: { permissionMode: "bypass_approvals" },
				codex: { permissionMode: "require_approvals" },
			},
			fingerprint: fingerprint(1),
		});
		const claude = renderHook(() =>
			useBackendLaunchPermission("perm-box", "claude"),
		);
		const codex = renderHook(() =>
			useBackendLaunchPermission("perm-box", "codex"),
		);
		const gemini = renderHook(() =>
			useBackendLaunchPermission("perm-box", "gemini"),
		);
		await waitFor(() => {
			expect(claude.result.current.state).toEqual({
				status: "ready",
				resolved: { mode: "skip_permissions", origin: "backend_default" },
			});
		});
		expect(codex.result.current.state).toEqual({
			status: "ready",
			resolved: { mode: "default", origin: "backend_default" },
		});
		expect(gemini.result.current.state).toEqual({
			status: "ready",
			resolved: { mode: "default", origin: "backend_fallback" },
		});
		expect(
			fake.requests.filter((r) => r.operation === "provider_launch_defaults.get"),
		).toHaveLength(1);
	});

	it("reports reading before the first read, unreadable on failure, and keeps the last read on later errors", () => {
		expect(backendLaunchPermissionState(undefined, "claude")).toEqual({
			status: "reading",
		});
		expect(backendLaunchPermissionState({ failed: true }, "claude")).toEqual({
			status: "unreadable",
		});
		expect(
			backendLaunchPermissionState(
				{
					failed: true,
					projection: {
						backend,
						readerVersion: 1,
						document: {
							schemaVersion: 1,
							revision: 0,
							defaults: {},
							fingerprint: fingerprint(0),
						},
					},
				},
				"claude",
			),
		).toEqual({
			status: "ready",
			resolved: { mode: "default", origin: "backend_fallback" },
		});
	});

	it("reads nothing without a profile", () => {
		const { result } = renderHook(() =>
			useBackendLaunchPermission(undefined, "claude"),
		);
		expect(result.current.state).toEqual({ status: "reading" });
		expect(mocks.invoke).not.toHaveBeenCalled();
	});
});
