// @vitest-environment jsdom
// The real recovery client and its ordering fence, over IPC that answers the
// providers' registry reads out of order.
import { expect, it, vi } from "vitest";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@/lib/ipc/dureBackendProfiles", () => ({
	listDureBackendProfiles: async () => [
		testDureBackendProfile("local", "local", { default: true }),
	],
}));
vi.mock("@/lib/ipc/hmux", () => ({
	appHomeInfo: async () => ({ appRoot: "/Users/me/.dure" }),
}));

import { accountProviders } from "@/lib/agents/providers";
import { useStore } from "@/store";
import {
	testDureBackendProfile,
	testDureBackendRouteAuthority,
} from "@/test/dureBackendRouteFixtures";
import { syncRegisteredAccounts } from "./registeredAccountSync";

const authority = testDureBackendRouteAuthority("local", "process-1");

it("keeps a provider's registry read that answers after another provider's", async () => {
	// Claude answers last, as a backend with more Claude logins does.
	const answers: Array<() => void> = [];
	invoke.mockImplementation(
		(_command: string, request: { body: { providerId: string } }) =>
			new Promise((resolve) => {
				const { providerId } = request.body;
				const answer = () =>
					resolve({
						schemaVersion: 1,
						backendId: "local",
						backendGeneration: "process-1",
						routeAuthority: authority,
						result: {
							schemaVersion: 1,
							policy: null,
							profiles:
								providerId === "claude"
									? [
											{
												schemaVersion: 1,
												providerId,
												referenceId: "claude-cli",
												credentialGeneration: "generation-cli",
											},
										]
									: [],
							agentRan: [],
						},
					});
				if (providerId === "claude") answers.push(answer);
				else answers.unshift(answer);
			}),
	);
	const read = syncRegisteredAccounts();
	await vi.waitFor(() =>
		expect(answers).toHaveLength(accountProviders().length),
	);
	for (const answer of answers) answer();
	const snapshots = await read;
	expect(snapshots.map(({ providerId }) => providerId).sort()).toEqual(
		[...accountProviders()].sort(),
	);
	expect(useStore.getState().accounts.map(({ id }) => id)).toEqual([
		"claude-cli",
	]);
});
