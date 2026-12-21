import { describe, expect, it } from "vitest";
import { presentLifecycleRow } from "@/lib/agents/chat/lifecycleRowPresentation";
import { t } from "@/lib/i18n";
import { sessionExitReason } from "../../../../cli/lib/contracts/agent-session-exit.mjs";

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

	it("says in words why a session whose new runtimes kept failing ended", () => {
		const detail = '{"reason":"runtime_start_failed"}';
		expect(presentLifecycleRow("session_exited", detail)).toEqual({
			kind: "notice",
			detail: t("agents.chat.sessionStartsFailed"),
			failed: false,
		});
		// A client before this mapping (0.2.149 to 0.3.4) presents the reason as
		// sessionExitReason reads it, as its generic exited line.
		expect(sessionExitReason(detail)).toBe("runtime_start_failed");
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
