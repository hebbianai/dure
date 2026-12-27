import { afterEach, expect, it, vi } from "vitest";
import { newActionId } from "./actionId";

afterEach(() => vi.unstubAllGlobals());

// `made_by_new` in agent_start.rs tells a person's start from an agent's
// order by this prefix.
it("starts every action's ID with press-, also without randomUUID", () => {
	expect(newActionId()).toMatch(/^press-[0-9a-f-]{36}$/);
	vi.stubGlobal("crypto", {});
	expect(newActionId()).toMatch(/^press-\d+-/);
});
