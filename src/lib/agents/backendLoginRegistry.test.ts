// @vitest-environment jsdom
import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
	useBackendLoginRegistries,
	useBackendLogins,
} from "@/lib/agents/backendLoginRegistry";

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
			expect(page.result.current.get("claude")?.profiles).toHaveLength(1),
		);
		// A provider whose read failed is absent.
		expect([...page.result.current.keys()]).toEqual(["claude"]);
		expect(registry.get.mock.calls).toEqual([
			["claude", undefined, { observeLogins: true }],
			["codex", undefined, { observeLogins: true }],
		]);
		// A menu of the same backend reads the same entry.
		const menu = renderHook(() =>
			useBackendLogins(profileId, "claude", { open: false, observe: true }),
		);
		expect(menu.result.current.registry).toBe(page.result.current.get("claude"));
		const before = page.result.current;
		page.rerender();
		expect(page.result.current).toBe(before);
	});
});
