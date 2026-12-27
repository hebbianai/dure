import { describe, expect, it } from "vitest";
import {
	presentLifecycleRow,
	sessionExitDetail,
	sessionHeldUntil,
} from "@/lib/agents/chat/lifecycleRowPresentation";
import { currentLang, t } from "@/lib/i18n";
import { clockTimeLabel } from "@/lib/ui/clockTime";

describe("presentLifecycleRow", () => {
	it("hides expected transitions", () => {
		expect(presentLifecycleRow("session_ready", null)).toEqual({
			kind: "hidden",
		});
		expect(presentLifecycleRow("turn_completed", null)).toEqual({
			kind: "hidden",
		});
	});

	it("hides a clean session exit entirely", () => {
		expect(
			presentLifecycleRow("session_exited", '{"code":0,"signal":null}'),
		).toEqual({ kind: "hidden" });
		expect(presentLifecycleRow("session_exited", null)).toEqual({
			kind: "hidden",
		});
	});

	it("humanizes abnormal exits instead of leaking raw JSON", () => {
		expect(
			presentLifecycleRow("session_exited", '{"code":1,"signal":null}'),
		).toEqual({ kind: "notice", detail: "exit 1", failed: false });
		expect(
			presentLifecycleRow("session_exited", '{"code":null,"signal":"SIGKILL"}'),
		).toEqual({ kind: "notice", detail: "signal SIGKILL", failed: false });
		expect(
			presentLifecycleRow("session_exited", '{"reason":"sdk_stream_failed"}'),
		).toEqual({ kind: "notice", detail: "sdk_stream_failed", failed: false });
	});

	it("keeps a failed restart separate from the timed hold", () => {
		const reason = "managed_provider_launch_failed: codex: thread/resume refused";
		expect(sessionHeldUntil(reason, 1_000)).toBeUndefined();
		for (const separator of ["\u2028", "\u2029"]) {
			expect(sessionExitDetail(reason.replace(" refused", `${separator}refused`), undefined)).toBe(
				sessionExitDetail(reason, undefined),
			);
		}
		expect(sessionExitDetail(reason, undefined)).toBe(
			t("agents.chat.restartRefused", {
				provider: "Codex",
				reason: "thread/resume refused",
			}),
		);
		expect(
			sessionExitDetail(
				"managed_provider_launch_failed: codex",
				undefined,
			),
		).toBe(t("agents.chat.runtimeRepair.startCause"));
	});

	it("says until when the backend holds a session whose new runtimes kept failing", () => {
		// The row passes the reason on as it is, as clients from 0.2.149 to
		// 0.3.4 show it: their generic exited line.
		expect(
			presentLifecycleRow(
				"session_exited",
				'{"reason":"runtime_start_failed"}',
			),
		).toEqual({
			kind: "notice",
			detail: "runtime_start_failed",
			failed: false,
		});
		const at = Date.UTC(2026, 11, 21, 7, 22);
		const until = at + 30 * 60 * 1000;
		expect(sessionHeldUntil("runtime_start_failed", at)).toBe(until);
		expect(sessionExitDetail("runtime_start_failed", until)).toBe(
			t("agents.chat.sessionStartsFailed", {
				time: clockTimeLabel(until, currentLang()),
			}),
		);
		expect(sessionHeldUntil("exit 143", at)).toBeUndefined();
		expect(sessionExitDetail("exit 143", undefined)).toBe("exit 143");
	});

	it("keeps failures and unknown payloads fully visible", () => {
		expect(presentLifecycleRow("session_failed", "relay crashed")).toEqual({
			kind: "notice",
			detail: "relay crashed",
			failed: true,
		});
		expect(presentLifecycleRow("session_exited", "not json")).toEqual({
			kind: "notice",
			detail: "not json",
			failed: false,
		});
		expect(presentLifecycleRow("some_new_state", "detail")).toEqual({
			kind: "notice",
			detail: "detail",
			failed: false,
		});
	});
});
