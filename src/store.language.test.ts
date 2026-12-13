// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { LANGUAGES } from "@/locales/languages";

vi.mock("@/lib/ipc/telemetry", () => ({ track: vi.fn() }));

/** A window's own copy of the app store, loading what is saved as it opens. */
async function openWindow(): Promise<typeof import("@/store")> {
	vi.resetModules();
	return import("@/store");
}

afterEach(() => {
	vi.resetModules();
	localStorage.clear();
});

describe("the chosen language", () => {
	it.each(LANGUAGES)("stays $name when another window opens and the app starts again", async ({ id }) => {
		const main = await openWindow();
		main.useStore.getState().setLanguage(id);
		await main.durableAppStorage.flush();

		const second = await openWindow();
		expect(second.useStore.getState().language).toBe(id);
		second.useStore.getState().addSpace({ name: "Second" });
		await second.durableAppStorage.flush();
		await main.rehydrateAppStoreFromDurableStorage();
		expect(main.useStore.getState().language).toBe(id);

		const restarted = await openWindow();
		expect(restarted.useStore.getState().language).toBe(id);
	});
});
