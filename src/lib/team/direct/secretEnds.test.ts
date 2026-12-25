// @vitest-environment jsdom
import { expect, it, vi } from "vitest";
import { secretCalls } from "@/lib/ipc/personalWorkspace";
import { readSecretEnds, secretEnd, whenShown } from "@/lib/team/direct/secretEnds";

vi.mock("@/lib/ipc/personalWorkspace", () => ({ secretCalls: { notices: vi.fn(), told: vi.fn() } }));

it("keeps one notice through reconnects, acknowledging it only when visible", async () => {
	const first = { conversation: "a", seq: 1, agent: "Writer" };
	const second = { ...first, seq: 2, agent: "Editor" };
	vi.mocked(secretCalls.notices).mockResolvedValueOnce({ notices: [first, second] })
		.mockResolvedValueOnce({ notices: [second] }).mockResolvedValue({ notices: [] });
	vi.mocked(secretCalls.told).mockResolvedValue({ schemaVersion: 1 });
	await readSecretEnds();
	await readSecretEnds();
	const notice = secretEnd.get();
	expect(notice?.agent).toBe(first.agent);
	expect(secretCalls.notices).toHaveBeenCalledOnce();
	let scroll!: (entry: { isIntersecting: boolean }[]) => void;
	vi.stubGlobal("IntersectionObserver", class {
		constructor(callback: typeof scroll) { scroll = callback; }
		observe() {}
		disconnect() {}
	});
	const visibility = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
	try {
		whenShown(notice!.shown)(document.body);
		scroll([{ isIntersecting: false }]);
		scroll([{ isIntersecting: true }]);
		expect(secretCalls.told).not.toHaveBeenCalled();
		visibility.mockReturnValue("visible");
		document.dispatchEvent(new Event("visibilitychange"));
		expect(secretCalls.told).toHaveBeenCalledWith("a", 1);
		notice?.shown();
		expect(secretCalls.told).toHaveBeenCalledOnce();
		notice?.dismiss();
		await vi.waitFor(() => expect(secretEnd.get()?.agent).toBe(second.agent));
		secretEnd.get()?.shown();
		secretEnd.get()?.dismiss();
		await vi.waitFor(() => expect(secretEnd.get()).toBeUndefined());
	} finally {
		visibility.mockRestore();
		vi.unstubAllGlobals();
	}
});
