import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { limitMoveSuggestion } from "./limitMoveSuggestion";

const suggestion = vi.hoisted(() => vi.fn());
vi.mock("./dureAccountRecovery", () => ({
	createAccountRecoveryClient: () => ({ suggestion }),
}));
const home = { providerId: "codex", referenceId: "home", credentialGeneration: "generation-1" };
beforeEach(() => {
	vi.useFakeTimers();
	suggestion.mockReset();
});
afterEach(() => {
	vi.useRealTimers();
});

it("gives one answer to every surface that asks about the same stop", async () => {
	suggestion.mockResolvedValueOnce(home).mockResolvedValueOnce(null);
	const pane = limitMoveSuggestion("local", "agent-shared", "stop-1");
	const work = limitMoveSuggestion("local", "agent-shared", "stop-1");
	expect(await Promise.all([pane, work])).toEqual([home, home]);
	expect(suggestion).toHaveBeenCalledOnce();
	// The next stop asks again, and so does the same one once usage moved on.
	expect(await limitMoveSuggestion("local", "agent-shared", "stop-2")).toBeNull();
	vi.advanceTimersByTime(60_000);
	suggestion.mockResolvedValueOnce(home);
	expect(await limitMoveSuggestion("local", "agent-shared", "stop-2")).toEqual(home);
});

it("names no account when the computer doesn't answer within a second", async () => {
	suggestion.mockReturnValue(new Promise(() => {}));
	const answer = limitMoveSuggestion("local", "agent-slow", "stop-1");
	await vi.advanceTimersByTimeAsync(1_000);
	expect(await answer).toBeNull();
});
