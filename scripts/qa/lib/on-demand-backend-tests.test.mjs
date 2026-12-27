import { describe, expect, it } from "vitest";
import { listedTests, NOT_IN_THE_NIGHTLY, selectOnDemandTests } from "./on-demand-backend-tests.mjs";

const left = { "a::needs_an_account": "needs an account" };
const providers = { live_one_: "one-conformance.mjs" };
const live = "a::live_one_answers";
const select = (listed, controlPlane = [live]) => selectOnDemandTests(listed, controlPlane, left, providers);

describe("the backend's on-demand tests", () => {
  it("are read from the test program's own list", () => {
    const output = "a::one: test\nb::two: test\r\nc::speed: benchmark\n\n2 tests, 1 benchmarks\n";
    expect(listedTests(output)).toEqual(["a::one", "b::two"]);
  });

  it("all run but the ones named with a reason and those a provider's script runs", () => {
    expect(select(["a::needs_an_account", live, "a::one", "b::two"])).toEqual(["a::one", "b::two"]);
    for (const reason of Object.values(NOT_IN_THE_NIGHTLY)) expect(reason).toMatch(/\w+ \w+/);
  });

  it("run here when they have a provider's words but aren't in the program its script runs", () => {
    expect(select(["a::needs_an_account", live, "b::live_one_waits"])).toEqual(["b::live_one_waits"]);
  });

  it("stop the run when a name left out is no longer a test, or none is left", () => {
    expect(() => select(["a::one", live])).toThrow("a::needs_an_account");
    expect(() => select(["a::needs_an_account", "a::one"], ["a::one"])).toThrow("live_one_");
    expect(() => select(["a::needs_an_account", live])).toThrow("no on-demand test");
  });

  it("stop the run when two test programs have a test of the same name", () => {
    expect(() => select(["a::needs_an_account", live, "a::one", "a::one"])).toThrow("a::one");
  });
});
