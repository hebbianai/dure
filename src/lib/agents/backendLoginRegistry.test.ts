// @vitest-environment jsdom
import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
	useBackendLoginNames,
	useBackendLoginRegistries,
	useBackendLogins,
	useKnownBackendLogins,
} from "@/lib/agents/backendLoginRegistry";

import { NO_PREVIOUS_BACKEND, usePreviousBackendStore } from "@/lib/platform/previousBackend";
import { childNeedsSignIn } from "@/lib/work/startSignIn";
import type { FailedStart } from "@/lib/work/failedStart";
import type { SshHostConfig } from "@/types";

const registry = vi.hoisted(() => ({ get: vi.fn() }));
vi.mock("@/lib/ipc/dureAccountRecovery", () => ({
	createAccountRecoveryClient: () => ({ get: registry.get }),
}));

const profile = (referenceId: string) => ({
	schemaVersion: 1,
	providerId: "claude",
	referenceId,
	credentialGeneration: `generation-${referenceId}`,
});
const snapshot = (...ids: string[]) => ({
	profiles: ids.map(profile),
	policy: null,
	logins: null,
});
let backend = 0;

describe("useBackendLogins", () => {
	let profileId: string;
	beforeEach(() => {
		registry.get.mockReset();
		// Every test reads a backend of its own: the cache outlives a test.
		profileId = `backend-${++backend}`;
	});

	it("trusts a sign-in for a waiting child only after its failure and on the same backend", async () => {
		const authority = {
			profileId, revision: "one", backend: { id: "remote", generation: "here" },
			target: { source: "ssh", hostId: profileId, remote: { host: "example.test", user: "dev", port: 22 } },
		} as FailedStart["authority"];
		const start = {
			authority, unlisted: { profile: profileId, sinceMs: 10 },
			login: { provider: "claude", referenceId: "claude-work" },
		} as FailedStart;
		const observed = {
			...snapshot("claude-work"), routeAuthority: authority,
			logins: new Map([["generation-claude-work", { signedIn: true, usage: null }]]),
		};
		const check = () => childNeedsSignIn(start, [], []);
		vi.useFakeTimers();
		try {
			vi.setSystemTime(5);
			registry.get.mockResolvedValue(observed);
			expect.soft(await check()).toBe(true);
			expect.soft(registry.get).toHaveBeenCalledWith("claude", authority, { observeLogins: true });
			vi.setSystemTime(15);
			registry.get.mockResolvedValueOnce({ ...observed, routeAuthority: { ...authority, revision: "other" } });
			expect.soft(await check()).toBe(true);
			registry.get.mockResolvedValueOnce({ ...observed, logins: null });
			expect.soft(await check()).toBe(true);
			expect(await check()).toBe(false);
			registry.get.mockRejectedValueOnce(new Error("offline"));
			expect(await check()).toBe(true);
		} finally {
			vi.useRealTimers();
		}
	});

	it("cannot infer the provider default on SSH from a registered login", async () => {
		const remote = { host: "example.test", user: "dev", port: 22 };
		const authority = {
			profileId, revision: "one", backend: { id: "remote", generation: "here" },
			target: { source: "ssh", hostId: profileId, remote },
		} as FailedStart["authority"];
		const start = {
			authority, unlisted: { profile: profileId, sinceMs: 10 }, login: { provider: "claude" },
		} as FailedStart;
		registry.get.mockResolvedValue({
			...snapshot("claude-work"), routeAuthority: authority,
			logins: new Map([["generation-claude-work", { signedIn: true, usage: null }]]),
		});
		const host = { ...remote, id: profileId, name: "Build" } as SshHostConfig;
		expect(await childNeedsSignIn(start, [], [host])).toBe(true);
		expect(registry.get).not.toHaveBeenCalled();
	});

	it("gives every surface the logins any of them read last (#1432)", async () => {
		registry.get.mockResolvedValueOnce(snapshot("claude-work"));
		const pane = renderHook(() =>
			useBackendLogins(profileId, "claude", { open: false, observe: true }),
		);
		await waitFor(() =>
			expect(pane.result.current.registry?.profiles).toHaveLength(1),
		);
		// The menu opens on another surface after a login was added on the host.
		registry.get.mockResolvedValueOnce(snapshot("claude-work", "claude-new"));
		renderHook(() =>
			useBackendLogins(profileId, "claude", { open: true, observe: true }),
		);
		await waitFor(() =>
			expect(pane.result.current.registry?.profiles).toHaveLength(2),
		);
		expect(registry.get).toHaveBeenNthCalledWith(1, "claude", undefined, {
			observeLogins: false,
		});
		expect(registry.get).toHaveBeenNthCalledWith(2, "claude", undefined, {
			observeLogins: true,
		});
	});

	it("reads once for every surface that names the backend first", async () => {
		registry.get.mockResolvedValue(snapshot("claude-work"));
		const read = () =>
			useBackendLogins(profileId, "claude", { open: false, observe: true });
		const first = renderHook(read);
		const second = renderHook(read);
		await waitFor(() => expect(first.result.current.registry).toBeDefined());
		expect(second.result.current.registry).toBe(first.result.current.registry);
		expect(registry.get).toHaveBeenCalledOnce();
	});

	it("reads again when one that failed is retried, and keeps a list once read", async () => {
		registry.get.mockRejectedValueOnce(new Error("unreachable"));
		const view = renderHook(() =>
			useBackendLogins(profileId, "claude", { open: false, observe: true }),
		);
		await waitFor(() => expect(view.result.current.failed).toBe(true));
		registry.get.mockResolvedValueOnce(snapshot("claude-work"));
		act(() => view.result.current.retry());
		await waitFor(() => expect(view.result.current.registry).toBeDefined());
		expect(view.result.current.failed).toBe(false);
		// A later failure leaves the list read before it offered.
		registry.get.mockRejectedValueOnce(new Error("unreachable"));
		act(() => view.result.current.retry());
		await waitFor(() => expect(registry.get).toHaveBeenCalledTimes(3));
		expect(view.result.current.registry?.profiles).toHaveLength(1);
		expect(view.result.current.failed).toBe(false);
	});

	it("says it is observing while the backend observes the logins it offers", async () => {
		registry.get.mockResolvedValueOnce(snapshot("claude-work"));
		let answer!: (value: unknown) => void;
		const { result, rerender } = renderHook(
			({ open }) =>
				useBackendLogins(profileId, "claude", { open, observe: true }),
			{ initialProps: { open: false } },
		);
		await waitFor(() => expect(result.current.registry).toBeDefined());
		registry.get.mockReturnValueOnce(
			new Promise((resolve) => {
				answer = resolve;
			}),
		);
		rerender({ open: true });
		await waitFor(() => expect(result.current.observing).toBe(true));
		expect(result.current.loading).toBe(false);
		await act(async () => answer(snapshot("claude-work")));
		expect(result.current.observing).toBe(false);
	});

	it("reads nothing without a profile", () => {
		renderHook(() =>
			useBackendLogins(undefined, "claude", { open: true, observe: true }),
		);
		expect(registry.get).not.toHaveBeenCalled();
	});
});

describe("useBackendLoginNames (#3901)", () => {
	let profileId: string;
	beforeEach(() => {
		registry.get.mockReset();
		profileId = `backend-${++backend}`;
	});

	it("starts one read for every row that names a login there, shared and never observed", async () => {
		let answer!: (value: unknown) => void;
		registry.get.mockReturnValueOnce(
			new Promise((resolve) => {
				answer = resolve;
			}),
		);
		const rows = [1, 2, 3].map(() =>
			renderHook(() => useBackendLoginNames(profileId, "claude")),
		);
		// A row that mounts while the read is out starts no second one.
		const late = renderHook(() => useBackendLoginNames(profileId, "claude"));
		expect(registry.get).toHaveBeenCalledOnce();
		expect(registry.get).toHaveBeenCalledWith("claude", undefined, {
			observeLogins: false,
		});
		await act(async () => answer(snapshot("claude-work")));
		for (const row of [...rows, late]) {
			expect(row.result.current?.profiles).toHaveLength(1);
		}
		// Nor does one that mounts after it answered.
		renderHook(() => useBackendLoginNames(profileId, "claude"));
		expect(registry.get).toHaveBeenCalledOnce();
	});

	it("reads nothing where a menu already read the backend's logins", async () => {
		registry.get.mockResolvedValueOnce(snapshot("claude-work"));
		const menu = renderHook(() =>
			useBackendLogins(profileId, "claude", { open: true, observe: true }),
		);
		await waitFor(() => expect(menu.result.current.registry).toBeDefined());
		const row = renderHook(() => useBackendLoginNames(profileId, "claude"));
		expect(row.result.current).toBe(menu.result.current.registry);
		expect(registry.get).toHaveBeenCalledOnce();
	});

	it("leaves the name as it was after a read that failed, and never asks again by itself", async () => {
		registry.get.mockRejectedValueOnce(new Error("unreachable"));
		const row = renderHook(() => useBackendLoginNames(profileId, "claude"));
		await waitFor(() => expect(registry.get).toHaveBeenCalledOnce());
		await act(async () => {});
		expect(row.result.current).toBeUndefined();
		// Another row, a card opened again, the same row drawn again: no read.
		row.rerender();
		renderHook(() => useBackendLoginNames(profileId, "claude"));
		row.unmount();
		renderHook(() => useBackendLoginNames(profileId, "claude"));
		expect(registry.get).toHaveBeenCalledOnce();
		// A menu that opens asks again, and the rows follow what it read.
		registry.get.mockResolvedValueOnce(snapshot("claude-work"));
		const later = renderHook(() => useBackendLoginNames(profileId, "claude"));
		renderHook(() =>
			useBackendLogins(profileId, "claude", { open: true, observe: false }),
		);
		await waitFor(() => expect(later.result.current?.profiles).toHaveLength(1));
		expect(registry.get).toHaveBeenCalledTimes(2);
	});

	it("reads nothing without a profile or a provider", () => {
		renderHook(() => useBackendLoginNames(undefined, "claude"));
		renderHook(() => useBackendLoginNames(profileId, undefined));
		expect(registry.get).not.toHaveBeenCalled();
	});
});

describe("useBackendLoginRegistries", () => {
	let profileId: string;
	beforeEach(() => {
		registry.get.mockReset();
		profileId = `backend-${++backend}`;
	});

	it("reads each provider into the entry every surface shares, by provider", async () => {
		registry.get.mockImplementation(async (provider: string) =>
			provider === "claude" ? snapshot("claude-work") : Promise.reject(new Error("no")),
		);
		const page = renderHook(() =>
			useBackendLoginRegistries(profileId, ["claude", "codex"], {
				open: true,
				observe: true,
			}),
		);
		await waitFor(() =>
			expect(page.result.current.registries.get("claude")?.profiles).toHaveLength(1),
		);
		expect(page.result.current.failed.has("codex")).toBe(true);
		// A provider whose read failed is absent.
		expect([...page.result.current.registries.keys()]).toEqual(["claude"]);
		expect(registry.get.mock.calls).toEqual([
			["claude", undefined, { observeLogins: true }],
			["codex", undefined, { observeLogins: true }],
		]);
		// A menu of the same backend reads the same entry.
		const menu = renderHook(() =>
			useBackendLogins(profileId, "claude", { open: false, observe: true }),
		);
		expect(menu.result.current.registry).toBe(page.result.current.registries.get("claude"));
		const before = page.result.current;
		page.rerender();
		expect(page.result.current).toBe(before);
	});
});

describe("this computer's logins while its backend starts (#4418)", () => {
	const tell = (start: "starting" | "failed" | "up" | null) =>
		act(async () => usePreviousBackendStore.setState({ shown: { ...NO_PREVIOUS_BACKEND, start } }));

	it("are being read, not failed, and are read again once it is up", async () => {
		registry.get.mockReset().mockRejectedValue(new Error("not started yet"));
		await tell("starting");
		const menu = renderHook(() => useBackendLogins("local", "claude", { open: false, observe: false }));
		const names = renderHook(() => useBackendLoginNames("local", "codex"));
		await waitFor(() => expect(registry.get).toHaveBeenCalledTimes(2));
		expect(menu.result.current).toMatchObject({ loading: true, failed: false });
		await tell("failed");
		expect(menu.result.current).toMatchObject({ failed: true });
		registry.get.mockResolvedValue(snapshot("claude-work"));
		await tell("up");
		await waitFor(() => expect(menu.result.current.registry?.profiles).toHaveLength(1));
		await waitFor(() => expect(names.result.current?.profiles).toHaveLength(1));
		expect(registry.get).toHaveBeenCalledTimes(4);
		menu.unmount();
		names.unmount();
		await tell(null);
	});
});

describe("useKnownBackendLogins", () => {
	let profileId: string;
	beforeEach(() => {
		registry.get.mockReset();
		profileId = `backend-${++backend}`;
	});

	it("returns a referentially stable snapshot over a populated store without starting any read", async () => {
		const empty = renderHook(() => useKnownBackendLogins(profileId, "claude"));
		expect(empty.result.current).toBeUndefined();
		expect(registry.get).not.toHaveBeenCalled();

		registry.get.mockResolvedValueOnce(snapshot("claude-work"));
		const reader = renderHook(() =>
			useBackendLogins(profileId, "claude", { open: true, observe: true }),
		);
		await waitFor(() => expect(reader.result.current.registry).toBeDefined());
		expect(registry.get).toHaveBeenCalledOnce();

		const known = renderHook(() => useKnownBackendLogins(profileId, "claude"));
		const first = known.result.current;
		expect(first?.registry).toBe(reader.result.current.registry);
		expect(typeof first?.readAtMs).toBe("number");
		known.rerender();
		expect(known.result.current).toBe(first);
		expect(registry.get).toHaveBeenCalledOnce();
	});
});
