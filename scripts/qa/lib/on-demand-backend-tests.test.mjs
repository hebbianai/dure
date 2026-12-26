import { describe, expect, it } from "vitest";
import { listedTests, NOT_IN_THE_NIGHTLY, selectOnDemandTests } from "./on-demand-backend-tests.mjs";

const left = { "a::needs_an_account": "needs an account" };
const providers = { live_one: "one-conformance.mjs" };

describe("the backend's on-demand tests", () => {
  it("are read from the test program's own list", () => {
    const output = "a::one: test\nb::two: test\r\nc::speed: benchmark\n\n2 tests, 1 benchmarks\n";
    expect(listedTests(output)).toEqual(["a::one", "b::two"]);
  });

  it("all run but the ones named with a reason", () => {
    expect(selectOnDemandTests(["a::needs_an_account", "a::live_one_answers", "a::one", "b::two"], left, providers)).toEqual(["a::one", "b::two"]);
    for (const reason of Object.values(NOT_IN_THE_NIGHTLY)) expect(reason).toMatch(/\w+ \w+/);
  });

  it("stop the run when a name left out is no longer a test, or none is left", () => {
    const live = "a::live_one_answers";
    expect(() => selectOnDemandTests(["a::one", live], left, providers)).toThrow("a::needs_an_account");
    expect(() => selectOnDemandTests(["a::needs_an_account", "a::one"], left, providers)).toThrow("live_one");
    expect(() => selectOnDemandTests(["a::needs_an_account", live], left, providers)).toThrow("no on-demand test");
  });

  it("stop the run when two test programs have a test of the same name", () => {
    expect(() => selectOnDemandTests(["a::needs_an_account", "a::one", "a::one"], left, providers)).toThrow("a::one");
  });
});
