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

	it("gives every cause one action", () => {
		expect(HUB_NOTICE_ACTION).toEqual({
			copied: "turn_on_here",
			broken: "start_over",
			backend_unsupported: "use_this_apps_backend",
			handover_failed: "try_again",
		});
	});
});
