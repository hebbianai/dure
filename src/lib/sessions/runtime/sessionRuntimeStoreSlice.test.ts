import { describe, expect, it } from "vitest";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import { hmuxSessionSummaryFixture } from "@/test/agentFixtures";
import {
	createSessionRuntimeStoreSlice,
	hasSessionAgentRuntimeObservation,
} from "./sessionRuntimeStoreSlice";

/** Minimal host harness — applies updater patches the way zustand's set does
 *  and counts identity-return no-ops, which the slice uses to skip listener
 *  notification on unchanged polling writes. */
function harness() {
	const slice = createSessionRuntimeStoreSlice((updater) => {
		const next = updater(host.state);
		if (next === host.state) {
			host.noops += 1;
			return;
		}
		host.state = { ...host.state, ...next };
	});
	const host = {
		noops: 0,
		state: { ...slice } as ReturnType<typeof createSessionRuntimeStoreSlice>,
	};
	return host;
}

const runtimeState = (
	terminalEpoch: string,
	revision: string,
): HmuxAgentRuntimeState =>
	({ terminalEpoch, revision }) as HmuxAgentRuntimeState;

describe("sessionRuntimeStoreSlice", () => {
	it("dates a session's activity when the Host shows its turn starting or ending, keeping the prompt", () => {
		const host = harness();
		const turn = (revision: string, activity: "working" | "waiting", count: string) =>
			({
				terminalEpoch: "e1",
				revision,
				activity,
				turnCompletedCount: count,
			}) as HmuxAgentRuntimeState;
		const pane = host.state.beginSessionAgentRuntimeObservation("shell-1");
		pane.publish(turn("1", "working", "0"));
		expect(host.state.sessionActivity["shell-1"]).toBeUndefined();

		host.state.setSessionAgentRuntimeState("shell-1", turn("2", "waiting", "1"));
		const ended = host.state.sessionActivity["shell-1"]?.at;
		expect(ended).toEqual(expect.any(Number));
		expect(host.state.sessionActivity["shell-1"]?.text).toBe("");

		host.state.setSessionActivity("shell-1", "Fix the build", (ended ?? 0) + 1);
		pane.publish(turn("3", "waiting", "1"));
		expect(host.state.sessionActivity["shell-1"]?.at).toBe((ended ?? 0) + 1);
		pane.publish(turn("4", "working", "1"));
		expect(host.state.sessionActivity["shell-1"]?.text).toBe("Fix the build");
	});

	it("keeps a current observer when a peer disconnects and restores an equal-revision snapshot", () => {
		const host = harness();
		const observed = () =>
			hasSessionAgentRuntimeObservation(
				host.state.sessionAgentRuntimeState.s1,
				host.state.sessionAgentRuntimeObservers.s1,
			);
		const background = host.state.beginSessionAgentRuntimeObservation("s1");
		expect(observed()).toBe(false);
		const snapshot = runtimeState("e1", "5");
		background.publish(snapshot);
		const pane = host.state.beginSessionAgentRuntimeObservation("s1");
		pane.publish(snapshot);
		background.dispose();
		expect(observed()).toBe(true);
		pane.dispose();
		expect(observed()).toBe(false);
		expect(host.state.sessionAgentRuntimeState.s1).toBe(snapshot);
		const reconnected = host.state.beginSessionAgentRuntimeObservation("s1");
		reconnected.publish({ ...snapshot });
		expect(observed()).toBe(true);
		expect(host.state.sessionAgentRuntimeState.s1).toBe(snapshot);
		background.dispose();
		background.publish(runtimeState("old", "99"));
		expect(observed()).toBe(true);
		expect(host.state.sessionAgentRuntimeState.s1).toBe(snapshot);
	});

	it("does not substantiate a newer Host with an older observer or resurrect forgotten runtime", () => {
		const host = harness();
		const old = host.state.beginSessionAgentRuntimeObservation("s1");
		old.publish(runtimeState("e1", "5"));
		host.state.setSessionAgentRuntimeState("s1", runtimeState("e2", "1"));
		old.publish(runtimeState("e1", "99"));
		expect(host.state.sessionAgentRuntimeState.s1.terminalEpoch).toBe("e2");
		expect(
			hasSessionAgentRuntimeObservation(
				host.state.sessionAgentRuntimeState.s1,
				host.state.sessionAgentRuntimeObservers.s1,
			),
		).toBe(false);
		host.state.forgetSessionRuntime(["s1"]);
		old.publish(runtimeState("e1", "6"));
		old.dispose();
		expect(host.state.sessionAgentRuntimeState.s1).toBeUndefined();
		expect(host.state.sessionAgentRuntimeObservers.s1).toBeUndefined();
	});

	it("does not invent an activity timestamp when a hook supplies only prompt text", () => {
		const host = harness();
		host.state.setSessionActivity("native", "Prompt restored on reconnect");
		expect(host.state.sessionActivity.native.at).toBeUndefined();
		host.state.setSessionActivity("native", "Actual provider work", 100);
		host.state.setSessionActivity("native", "Different presentation text");
		expect(host.state.sessionActivity.native.at).toBe(100);
	});

	it("preserves provider time on replay and advances unchanged prompts on new activity", () => {
		const host = harness();
		host.state.setSessionActivity("chat", "Review", 100);
		host.state.setSessionActivity("chat", "Review", 200);
		expect(host.state.sessionActivity.chat).toEqual({
			text: "Review",
			at: 200,
		});
		const latest = host.state.sessionActivity.chat;
		host.state.setSessionActivity("chat", "Old prompt", 150);
		host.state.setSessionActivity("chat", "Review", 200);
		expect(host.state.sessionActivity.chat).toBe(latest);
		host.state.setSessionActivity("chat", "", 300);
		expect(host.state.sessionActivity.chat).toEqual({
			text: "Review",
			at: 300,
		});
	});

	it("tells a time that only moves in steps, and a new prompt at once", () => {
		const host = harness();
		const at = () => host.state.sessionActivity.chat?.at;
		host.state.setSessionActivity("chat", "Review", 1_000, 15_000);
		const told = host.state.sessionActivity;
		host.state.setSessionActivity("chat", "Review", 15_999, 15_000);
		// A bounded tail that omits the prompt is no new prompt.
		host.state.setSessionActivity("chat", "", 15_999, 15_000);
		expect(host.state.sessionActivity).toBe(told);
		host.state.setSessionActivity("chat", "Review", 16_000, 15_000);
		expect(at()).toBe(16_000);

		// However little later its sender's clock puts it.
		host.state.setSessionActivity("chat", "And the tests", 16_001, 15_000);
		expect(host.state.sessionActivity.chat).toEqual({ text: "And the tests", at: 16_001 });

		// The turn ended: its last moment is exact.
		host.state.setSessionActivity("chat", "And the tests", 16_500);
		expect(at()).toBe(16_500);
	});

	it("keeps the human prompt when internal task notifications arrive or replay", () => {
		const host = harness();
		host.state.setSessionActivity("s1", "Analyze the image", 100);
		const notification = "<task-notification><task-id>b3jd014iq</task-id><status>completed</status></task-notification>";
		host.state.setSessionActivity("s1", notification);
		expect(host.state.sessionActivity.s1).toEqual({ text: "Analyze the image", at: 100 });
		host.state.setSessionActivity("s1", notification, 200);
		expect(host.state.sessionActivity.s1).toEqual({ text: "Analyze the image", at: 200 });
	});
	it("keeps a prompt's words without the images the person attached", () => {
		const host = harness();
		host.state.setSessionActivity(
			"s1",
			"[Image #1] which bar is off?\n\nRead the attached image 1 before starting: /a/1.png",
			100,
		);
		expect(host.state.sessionActivity.s1?.text).toBe("which bar is off?");
	});
	it("같은 활동 값의 재기록은 state 자신을 반환한다 (리스너 통지 생략)", () => {
		const host = harness();
		host.state.setAgentActivity("a1", "working");
		host.state.setAgentActivity("a1", "working");
		expect(host.noops).toBe(1);
		expect(host.state.agentActivity.a1).toBe("working");
	});

	it("changing provider title frames normalize before listener notification", () => {
		const host = harness();
		host.state.setSessionTitle("s1", "⠋ terminal-parsing");
		const titles = host.state.sessionTitle;
		host.state.setSessionTitle("s1", "⠙ terminal-parsing");

		expect(host.noops).toBe(1);
		expect(host.state.sessionTitle).toBe(titles);
		expect(host.state.sessionTitle.s1).toBe("terminal-parsing");
	});

	it("에이전트 런타임 상태는 같은 epoch에서 revision 역행을 거부한다", () => {
		const host = harness();
		host.state.setSessionAgentRuntimeState("s1", runtimeState("e1", "5"));
		host.state.setSessionAgentRuntimeState("s1", runtimeState("e1", "4"));
		expect(host.state.sessionAgentRuntimeState.s1.revision).toBe("5");
		// epoch가 바뀌면 revision 비교 없이 새 세대가 이긴다.
		host.state.setSessionAgentRuntimeState("s1", runtimeState("e2", "1"));
		expect(host.state.sessionAgentRuntimeState.s1.revision).toBe("1");
	});

	it("forgetSessionRuntime drops only the forgotten sessions' records", () => {
		const host = harness();
		host.state.setSessionCwd("gone", "/a");
		host.state.setSessionCwd("kept", "/b");
		host.state.setSessionTitle("gone", "Gone");
		host.state.setSessionTitle("kept", "Kept");
		host.state.forgetSessionRuntime(["gone"]);
		expect(host.state.sessionCwd).toEqual({ kept: "/b" });
		expect(host.state.sessionTitle).toEqual({ kept: "Kept" });
	});

	it("a session's provider is the one the Host named last, and repeating it is a no-op", () => {
		const host = harness();
		host.state.setSessionAgent("s1", null);
		host.state.setSessionAgent("s1", "codex");
		host.state.setSessionAgent("s1", "codex");
		expect(host.noops).toBe(1);
		expect(host.state.sessionAgent).toEqual({ s1: "codex" });
		host.state.setSessionAgent("s1", null);
		expect(host.state.sessionAgent).toEqual({ s1: null });
	});

	it("singular Hmux metadata writes retain their exact no-op semantics", () => {
		const host = harness();
		const session = hmuxSessionSummaryFixture({
			workspaceId: "workspace",
			sessionId: "session",
		});
		host.state.setHmuxSessionMetadata(session);
		const metadata = host.state.hmuxSessionMetadata;
		const key = hmuxSessionMetadataKey("workspace", "session");
		const entry = metadata[key];

		host.state.setHmuxSessionMetadata({ ...session });

		expect(host.noops).toBe(1);
		expect(host.state.hmuxSessionMetadata).toBe(metadata);
		expect(host.state.hmuxSessionMetadata[key]).toBe(entry);
	});

	it("빈 활동 텍스트와 동일 텍스트 재기록은 레코드를 만들지 않는다", () => {
		const host = harness();
		host.state.setSessionActivity("s1", "   ");
		expect(host.state.sessionActivity).toEqual({});
		host.state.setSessionActivity("s1", "fix tests");
		const first = host.state.sessionActivity.s1;
		host.state.setSessionActivity("s1", "fix tests");
		expect(host.state.sessionActivity.s1).toBe(first);
	});
});
