import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { HubSessions } from "./allSessions";
import { invoke } from "./invokeCommand";
import { createSecretEnds } from "./secretEnds";
import { t } from "./i18n";

vi.mock("./invokeCommand", () => ({ invoke: vi.fn() }));
const hub: HubSessions = { hubId: "study", hubLabel: "Study computer", reachable: true, sessions: [], secretV1: true, secretUntilV1: true };
const ipc = vi.mocked(invoke);
const end = { conversation: "direct", seq: 7, agent: "release-review-and-publishing-assistant" };
let visible = true;
let target: HTMLElement;
let observe: (entries: { isIntersecting: boolean }[]) => void;
let notices: ReturnType<typeof createSecretEnds>;
const strip = document.createElement("div");
const frame = () => vi.advanceTimersByTimeAsync(20);

beforeEach(() => {
	vi.useFakeTimers();
	vi.stubGlobal("requestAnimationFrame", (draw: () => void) => setTimeout(draw, 16));
	vi.stubGlobal("cancelAnimationFrame", clearTimeout);
	vi.stubGlobal("IntersectionObserver", class {
		constructor(callback: typeof observe) { observe = callback; }
		observe(node: HTMLElement) { target = node; }
		disconnect() {}
	});
	vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
	visible = true;
	document.body.append(strip);
	notices = createSecretEnds(() => visible);
});
afterEach(() => {
	notices.dispose();
	document.body.replaceChildren();
	vi.useRealTimers();
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
	ipc.mockReset();
});

it("does not spend a notice behind a conversation and reads the next only on close", async () => {
	let release!: (value: unknown) => void;
	ipc.mockReturnValueOnce(new Promise((done) => { release = done; })).mockResolvedValueOnce({ result: "told" })
		.mockResolvedValueOnce({ result: "notice", notice: { conversation: "next", seq: 9 } });
	notices.listed([hub]);
	notices.mount(strip);
	expect(ipc).not.toHaveBeenCalled();
	await frame();
	expect(ipc).toHaveBeenCalledWith("hub_secret", { id: hub.hubId, input: { op: "notice" } });
	visible = false;
	release({ result: "notice", notice: end });
	await frame();
	expect(strip.nextSibling).toBeNull();
	visible = true;
	notices.mount(strip);
	expect(strip.nextSibling?.textContent).toContain(t("team.secret.stopNotice", { agent: end.agent }));
	expect(strip.nextSibling?.textContent).toContain(hub.hubLabel);
	expect(target.textContent).toBe(t("team.secret.stopNotice", { agent: end.agent }));
	expect(target.querySelectorAll("wbr")).toHaveLength(4);
	observe([{ isIntersecting: false }]);
	expect(ipc).toHaveBeenCalledOnce();
	observe([{ isIntersecting: true }]);
	expect(ipc).toHaveBeenLastCalledWith("hub_secret", { id: hub.hubId, input: { op: "told", conversation: "direct", seq: 7 } });
	notices.mount(strip);
	await frame();
	expect(ipc).toHaveBeenCalledTimes(2);
	document.querySelector("button")!.click();
	await frame();
	expect(strip.nextSibling?.textContent).toContain(t("team.secret.stopNoticeUnnamed"));
});

it("reads once per paired connection and foreground, skipping older computers", async () => {
	ipc.mockResolvedValue({ result: "notice", notice: null });
	const list = [hub, { ...hub, hubId: "old", secretUntilV1: undefined }];
	notices.listed(list);
	notices.mount(strip);
	await frame();
	notices.listed(list);
	notices.mount(strip);
	await frame();
	expect(ipc).toHaveBeenCalledOnce();
	notices.listed([]);
	notices.listed(list);
	notices.mount(strip);
	await frame();
	expect(ipc).toHaveBeenCalledTimes(2);
	const state = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
	document.dispatchEvent(new Event("visibilitychange"));
	state.mockReturnValue("visible");
	document.dispatchEvent(new Event("visibilitychange"));
	await frame();
	expect(ipc).toHaveBeenCalledTimes(3);
});
