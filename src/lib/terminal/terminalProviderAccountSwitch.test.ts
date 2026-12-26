import { expect, it, vi } from "vitest";
import { switchProviderRowAccount } from "./terminalProviderAccountSwitch";

it("changes the next launch only for a free CLI", () => {
  const setAccount = vi.fn();
  expect(switchProviderRowAccount({ agentId: "a1", provider: "claude" }, "acc", setAccount)).toBe(false);
  expect(switchProviderRowAccount({}, "acc", setAccount)).toBe(false);
  expect(setAccount).not.toHaveBeenCalled();
  switchProviderRowAccount({ provider: "claude" }, "acc", setAccount);
  switchProviderRowAccount({ provider: "claude" }, null, setAccount);
  expect(setAccount.mock.calls).toEqual([["claude", "acc"], ["claude", undefined]]);
});
