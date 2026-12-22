// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { BackendLogins } from "@/lib/agents/backendLoginRegistry";
import * as place from "@/lib/work/cloudPlace";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useCloudEnvironments } from "./useCloudEnvironments";

const chosen = () => useWorkNewStore.getState().choices?.cloud;
function usePicker(generation = "one") {
	const logins: BackendLogins = {
		loading: false,
		observing: false,
		failed: false,
		retry() {},
		registry: {
			profiles: [
				{
					schemaVersion: 1,
					providerId: "codex",
					referenceId: "work",
					credentialGeneration: generation,
				},
			],
			policy: null,
			logins: null,
		},
	};
	return useCloudEnvironments(
		true,
		useWorkNewStore().choices!,
		logins,
		"/repo",
	);
}

beforeEach(() => {
	useWorkNewStore.setState({
		attempt: null,
		choices: {
			cloud: { kind: "cloud" },
			projectId: "one",
			hostId: null,
			provider: "codex",
			accountId: "work",
			model: null,
			effort: null,
			permission: "inherit",
			name: null,
			reportsTo: null,
		},
	});
});
afterEach(() => {
	cleanup();
	vi.restoreAllMocks();
});

it("restores the project choice without opening the menu and resets on a new login generation", async () => {
	const read = vi
		.spyOn(place, "readCloudEnvironments")
		.mockResolvedValueOnce({ recent: [], lastUsed: "org~asenvcfg_a" })
		.mockResolvedValueOnce({ recent: [] });
	const { result, rerender } = renderHook(usePicker, { initialProps: "one" });
	await waitFor(() => expect(result.current.loading).toBe(false));
	expect(read).toHaveBeenCalledWith("codex", "work", "one", "/repo");
	expect(chosen()).toEqual({ kind: "cloud", environmentId: "org~asenvcfg_a" });
	rerender("two");
	await waitFor(() => expect(result.current.loading).toBe(false));
	expect(chosen()).toEqual({ kind: "cloud" });
});

it("does not overwrite an explicit Default or accept a previous account's late answer", async () => {
	const pending: ((items: place.CloudChoices) => void)[] = [];
	vi.spyOn(place, "readCloudEnvironments").mockImplementation(
		() => new Promise((resolve) => pending.push(resolve)),
	);
	const { result, rerender } = renderHook(usePicker, { initialProps: "one" });
	rerender("two");
	expect(result.current.loading).toBe(true);
	act(() => useWorkNewStore.getState().change({ cloud: { kind: "cloud" } }));
	await act(async () => pending[1]({ recent: [], lastUsed: "asenvcfg_test" }));
	await act(async () => pending[0]({ recent: [], lastUsed: "asenvcfg_old" }));
	expect(result.current.choices.lastUsed).toBe("asenvcfg_test");
	expect(chosen()).toEqual({ kind: "cloud" });
});
