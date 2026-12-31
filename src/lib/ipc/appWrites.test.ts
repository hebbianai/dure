import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { answerAppWrite, followAppWrites } from "./appWrites";

const mocks = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn(), stop: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@/lib/platform/tauriBridge", () => ({ listenWhenReady: mocks.listen }));

const waiting = {
	id: "b".repeat(32), name: "Library", host: "docs.example", address: "https://docs.example/mcp",
	tool: "add_comment", agentId: "helper", projectId: "garden", sessionId: "session", workspaceId: "workspace", arguments: "{}", description: "",
	status: "waiting", askedMs: 1, answeredMs: null, repeat: false,
	destructive: true, toolChanged: false, saved: null, ruleId: null,
};
const show = vi.fn();
let stop: () => void;
beforeEach(() => {
	vi.clearAllMocks();
	mocks.listen.mockResolvedValue(mocks.stop);
	mocks.invoke.mockResolvedValue([waiting]);
	stop = followAppWrites(show);
});
afterEach(() => stop());

it("reads after subscribing and ignores events' contents and stale or disposed snapshots", async () => {
	await vi.waitFor(() => expect(show).toHaveBeenCalledWith([waiting]));
	expect(mocks.listen).toHaveBeenCalledWith("app-write-requests-changed", expect.any(Function));
	const refresh = mocks.listen.mock.calls[0][1];
	expect(mocks.invoke).toHaveBeenCalledWith("app_write_requests");
	let finish!: (result: unknown) => void;
	mocks.invoke.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; })).mockResolvedValueOnce([]);
	const stale = refresh();
	await refresh({ payload: [waiting] });
	expect(show).toHaveBeenLastCalledWith([]);
	finish([waiting]);
	await stale;
	stop();
	await refresh();
	expect(show).toHaveBeenCalledTimes(2);
	expect(mocks.stop).toHaveBeenCalledOnce();
});

it("keeps the withdrawn card beside the next waiting request", async () => {
	await vi.waitFor(() => expect(show).toHaveBeenCalledWith([waiting]));
	const withdrawn = { ...waiting, status: "withdrawn", answeredMs: 42 };
	const next = { ...waiting, id: "c".repeat(32) };
	mocks.invoke.mockResolvedValueOnce([withdrawn, next]);
	await mocks.listen.mock.calls[0][1]();
	expect(show).toHaveBeenLastCalledWith([withdrawn, next]);
});

it("withdraws stale choices when a snapshot is invalid or unavailable", async () => {
	await vi.waitFor(() => expect(show).toHaveBeenCalledWith([waiting]));
	const refresh = mocks.listen.mock.calls[0][1];
	for (const invalid of [{ host: "other.example" }, { arguments: {} }, { status: "unknown" }, { id: "invalid" },
		{ destructive: undefined }, { toolChanged: "true" }, { ruleId: "b".repeat(32) }, { saved: true }]) {
		mocks.invoke.mockResolvedValueOnce([{ ...waiting, ...invalid }]);
		await refresh();
		expect(show).toHaveBeenLastCalledWith([]);
	}
	mocks.invoke.mockRejectedValueOnce(new Error("private information"));
	await refresh();
	expect(show).toHaveBeenLastCalledWith([]);
});

it("keeps a local card beside a malformed server request", async () => {
	await vi.waitFor(() => expect(show).toHaveBeenCalledWith([waiting]));
	const remote = {
		profile: "cedar", server: "cedar", profiles: ["cedar", "another"], agent: "Robin", project: "Garden",
		target: { source: "ssh", hostId: "cedar", remote: { host: "cedar.example", port: 22, user: "sprout" } },
	};
	const other = { ...waiting, id: "a".repeat(32), remote };
	mocks.invoke.mockResolvedValueOnce([
		{ ...other, sessionId: "" }, waiting, { ...other, workspaceId: "" },
		{ ...other, remote: { ...remote, profiles: ["local"] } }, other,
	]);
	await mocks.listen.mock.calls[0][1]();
	expect(show).toHaveBeenLastCalledWith([waiting, other]);
});

it("sends only the desktop ID and decision and requires a confirmed reply", async () => {
	await vi.waitFor(() => expect(show).toHaveBeenCalled());
	mocks.invoke.mockResolvedValueOnce(true).mockResolvedValueOnce(false).mockResolvedValueOnce("yes");
	expect(await answerAppWrite(waiting.id, "deny")).toBe(true);
	expect(mocks.invoke).toHaveBeenLastCalledWith("app_write_answer", { id: waiting.id, choice: "deny" });
	expect(await answerAppWrite(waiting.id, "once")).toBe(false);
	await expect(answerAppWrite(waiting.id, "always")).rejects.toThrow();
	expect(mocks.invoke).toHaveBeenLastCalledWith("app_write_answer", { id: waiting.id, choice: "always" });
});

it("reads rule history and rejects an invalid rule identity", async () => {
	await vi.waitFor(() => expect(show).toHaveBeenCalledWith([waiting]));
	const history = { ...waiting, status: "allowed", answeredMs: 42, ruleId: "d".repeat(32) };
	mocks.invoke.mockResolvedValueOnce([history]).mockResolvedValueOnce([{ ...history, ruleId: "invalid" }]);
	await mocks.listen.mock.calls[0][1]();
	expect(show).toHaveBeenLastCalledWith([history]);
	await mocks.listen.mock.calls[0][1]();
	expect(show).toHaveBeenLastCalledWith([]);
});
