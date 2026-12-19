import { beforeEach, expect, it, vi } from "vitest";
import { canRunBrowserOn } from "./browserAvailability";

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));

const route = {
	schemaVersion: 1,
	profileId: "ssh-rts",
	revision: `sha256:${"a".repeat(64)}`,
	backend: { id: "backend:one", generation: "generation:one" },
	target: { source: "local", hostId: "local" },
};
let state: string;

beforeEach(() => {
	mocks.invoke.mockReset();
	mocks.invoke.mockImplementation(async (command, args) => {
		if (command === "dure_backend_route_assert") return route;
		return {
			schemaVersion: 1,
			backendId: route.backend.id,
			backendGeneration: route.backend.generation,
			routeAuthority: args.route.authority,
			result: {
				schemaVersion: 1,
				operation_id: null,
				replayed: false,
				result: { state },
			},
		};
	});
});

it.each([
	["unsupported", false],
	["ready", true],
	["missing", true],
	["installing", true],
	["failed", true],
])("takes the backend's own answer: %s", async (answered, able) => {
	state = answered;
	expect(await canRunBrowserOn("ssh-rts")).toBe(able);
	expect(mocks.invoke).toHaveBeenNthCalledWith(
		1,
		"dure_backend_route_assert",
		{ route: { kind: "selected", profileId: "ssh-rts" } },
	);
	// It only asks: an install is the person's own step in the pane.
	expect(mocks.invoke).toHaveBeenNthCalledWith(
		2,
		"dure_backend_request",
		expect.objectContaining({ body: { kind: "runtime_status" } }),
	);
});

it("counts a backend it can't reach as able, so its pane says what is wrong", async () => {
	mocks.invoke.mockRejectedValue(new Error("unreachable"));
	expect(await canRunBrowserOn("ssh-rts")).toBe(true);
});
