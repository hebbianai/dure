import { describe, expect, it } from "vitest";
import { HUB_NOTICE_ACTION, WAITING_HOST, readHubHostState } from "./hostState";

describe("readHubHostState", () => {
	it("reads each route and each notice the host task publishes", () => {
		expect(readHubHostState({ route: "backend", notice: null })).toEqual({
			route: "backend",
			notice: null,
		});
		expect(readHubHostState({ route: "waiting", notice: null })).toEqual(
			WAITING_HOST,
		);
		expect(
			readHubHostState({ route: "backend", notice: { cause: "copied" } }).notice,
		).toEqual({
			cause: "copied",
		});
		expect(
			readHubHostState({
				route: "backend",
				notice: { cause: "broken", reason: "unreadable" },
			}).notice,
		).toEqual({ cause: "broken", reason: "unreadable" });
		expect(
			readHubHostState({
				route: "waiting",
				notice: { cause: "handover_failed", reason: "unreadable" },
			}),
		).toEqual({
			route: "waiting",
			notice: { cause: "handover_failed", reason: "unreadable" },
		});
	});

	it("reads what keeps the backend from hosting, with its file", () => {
		const locked = { cause: "lock_failed", file: "/Users/dev/.dure/phone-hub.lock", reason: "denied" };
		const unread = { cause: "mutes_unreadable", reason: "no such table" };
		for (const notice of [locked, unread]) {
			expect(readHubHostState({ route: "backend", notice }).notice).toEqual(notice);
		}
		const fileless = { cause: "lock_failed", reason: "denied" };
		expect(readHubHostState({ route: "backend", notice: fileless }).notice).toBeNull();
	});

	it("reads anything it does not know as waiting with no notice", () => {
		expect(readHubHostState(undefined)).toEqual(WAITING_HOST);
		expect(readHubHostState({ route: "elsewhere", notice: null })).toEqual(
			WAITING_HOST,
		);
		expect(
			readHubHostState({ route: "backend", notice: { cause: "broken" } }),
		).toEqual({
			route: "backend",
			notice: null,
		});
		expect(
			readHubHostState({ route: "backend", notice: { cause: "new" } }).notice,
		).toBeNull();
	});

	it("gives every cause one action, and none to what ends by itself", () => {
		expect(HUB_NOTICE_ACTION).toEqual({
			copied: "turn_on_here",
			broken: "start_over",
			backend_unsupported: "use_this_apps_backend",
			handover_failed: "try_again",
			lock_failed: null,
			mutes_unreadable: null,
		});
	});
});
