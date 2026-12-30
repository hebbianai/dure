import { beforeEach, describe, expect, it, vi } from "vitest";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import type { StartNewAgentRequest } from "./newAgentDraft";

const mocks = vi.hoisted(() => ({
	prepareNewAgentStart: vi.fn(),
	enqueueAgentStart: vi.fn(),
	refreshWorkStartQueue: vi.fn(),
}));

vi.mock("./startNewAgent", () => ({
	prepareNewAgentStart: mocks.prepareNewAgentStart,
}));
vi.mock("@/lib/ipc/dureAgentStartQueue", () => ({
	enqueueAgentStart: mocks.enqueueAgentStart,
}));
vi.mock("./workStartQueueRuntime", () => ({
	refreshWorkStartQueue: mocks.refreshWorkStartQueue,
}));

import { queueNewAgent } from "./queueNewAgent";

const route = testDureBackendRouteAuthority("local", "gen-1", "local");

function baseRequest(
	overrides: Partial<StartNewAgentRequest> = {},
): StartNewAgentRequest {
	return {
		requestId: "req-1",
		projectId: null,
		hostId: null,
		provider: "claude",
		accountId: null,
		accountChoice: "app_selected",
		model: null,
		effort: null,
		permission: "inherit",
		name: null,
		reportsTo: null,
		body: "Run tests",
		files: [],
		...overrides,
	};
}

beforeEach(() => {
	mocks.prepareNewAgentStart.mockReset();
	mocks.enqueueAgentStart.mockReset();
	mocks.refreshWorkStartQueue.mockReset();
});

describe("queueNewAgent", () => {
	it("queues the Auto intent without freezing the suggested provider or account", async () => {
		const body = { schemaVersion: 1, providerId: "auto", permissionOverride: "require_approvals",
			idempotencyKey: "req-1", note: "Run tests", place: { kind: "project", projectId: "p" } };
		mocks.prepareNewAgentStart.mockResolvedValue({ route, body });
		mocks.enqueueAgentStart.mockResolvedValue({ kind: "queued" });
		await queueNewAgent(baseRequest({ autoProvider: true, provider: "claude" }));
		expect(mocks.enqueueAgentStart).toHaveBeenCalledOnce();
		expect(mocks.enqueueAgentStart.mock.calls[0][1].start).toEqual(body);
	});

	it("reuses prepareNewAgentStart, forwards accountChoice when valid, and refreshes the queue", async () => {
		mocks.prepareNewAgentStart.mockResolvedValue({
			route,
			body: {
				schemaVersion: 1,
				idempotencyKey: "req-1",
				note: "Run tests",
				attachments: [],
				place: { kind: "no_project" },
				providerId: "claude",
				executionProfile: { kind: "provider_default" },
			},
		});
		mocks.enqueueAgentStart.mockResolvedValue({
			kind: "queued",
			item: { queueId: "queue-1", position: 1, title: "Run tests" },
			room: {
				workingAgents: 4,
				maxWorking: 4,
				configuredMaxWorking: null,
				autoMaxWorking: 4,
				loadLevel: "normal",
				memoryLevel: "normal",
			},
			routeAuthority: route,
		});

		const result = await queueNewAgent(baseRequest());
		expect(result.profileId).toBe("local");
		expect(mocks.enqueueAgentStart).toHaveBeenCalledWith(
			"local",
			expect.objectContaining({
				idempotencyKey: "req-1",
				source: "desktop_or_cli",
				start: expect.objectContaining({
					accountChoice: "app_selected",
					providerId: "claude",
				}),
			}),
			route,
		);
		expect(mocks.refreshWorkStartQueue).toHaveBeenCalledWith("local");
	});

	it("omits accountChoice when credential_reference lacks credential_generation", async () => {
		mocks.prepareNewAgentStart.mockResolvedValue({
			route,
			body: {
				schemaVersion: 1,
				idempotencyKey: "req-2",
				note: "Run tests",
				attachments: [],
				place: { kind: "no_project" },
				providerId: "claude",
				executionProfile: {
					kind: "credential_reference",
					reference_id: "acct-1",
				},
			},
		});
		mocks.enqueueAgentStart.mockResolvedValue({
			kind: "queued",
			item: { queueId: "queue-2", position: 1, title: "Run tests" },
			room: {
				workingAgents: 1,
				maxWorking: 4,
				configuredMaxWorking: null,
				autoMaxWorking: 4,
				loadLevel: "normal",
				memoryLevel: "normal",
			},
			routeAuthority: route,
		});

		await queueNewAgent(baseRequest({ requestId: "req-2", accountChoice: "fixed" }));
		const [, input] = mocks.enqueueAgentStart.mock.calls[0];
		expect(input.start.accountChoice).toBeUndefined();
	});

	it("refuses cloud starts cleanly", async () => {
		await expect(
			queueNewAgent(baseRequest({ cloud: { kind: "cloud" } })),
		).rejects.toThrow();
		expect(mocks.prepareNewAgentStart).not.toHaveBeenCalled();
	});
});
