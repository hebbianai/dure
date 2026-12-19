// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import { mainWindowMirrorBus } from "@/test/mainWindowMirrorBus";

const COALESCE_MS = 100;
const remote = { host: "build.example.test", port: 22, user: "dure" };
const OUTDATED: BackendStatus[] = [
	{
		profileId: "build-vm",
		remote,
		kind: "outdated",
		reason: "features",
		version: "0.2.90",
	},
	{ profileId: "gpu-box", remote: null, kind: "unreachable" },
	{
		profileId: "lab",
		remote,
		kind: "unreachable",
		jumpHost: { name: "bastion", failure: "hostKey" },
	},
];

/** One window's own copy of the modules: windows share no memory. */
async function openWindow() {
	vi.resetModules();
	const [{ useBackendCompatibilityStore }, { backendStatusWindowMirror }] =
		await Promise.all([
			import("@/lib/platform/backendCompatibilityStore"),
			import("./backendStatusWindowMirror"),
		]);
	return {
		store: useBackendCompatibilityStore,
		mirror: backendStatusWindowMirror,
	};
}

const stops: Array<() => void> = [];

beforeEach(() => vi.useFakeTimers());
afterEach(async () => {
	for (const stop of stops.splice(0).reverse()) stop();
	await vi.advanceTimersByTimeAsync(0);
	vi.useRealTimers();
});

it("shows every window the backends the main window watches, until it closes", async () => {
	const bus = mainWindowMirrorBus<BackendStatus[]>();
	const main = await openWindow();
	const second = await openWindow();
	stops.push(main.mirror.publish(bus.transport));
	stops.push(second.mirror.follow(bus.transport));

	main.store.setState({ backends: OUTDATED });
	await vi.advanceTimersByTimeAsync(COALESCE_MS);
	expect(second.store.getState().backends).toEqual(OUTDATED);

	// A payload that does not read whole changes nothing.
	for (const partial of [
		{ kind: "outdated" },
		{ kind: "unreachable", jumpHost: { name: "bastion" } },
	]) {
		bus.deliver([{ profileId: "build-vm", remote, ...partial }]);
		expect(second.store.getState().backends).toEqual(OUTDATED);
	}

	bus.destroyMain();
	expect(second.store.getState().backends).toEqual([]);
});
