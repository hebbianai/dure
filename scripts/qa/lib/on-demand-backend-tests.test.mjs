import { describe, expect, it } from "vitest";
import { listedTests, NOT_IN_THE_NIGHTLY, selectOnDemandTests } from "./on-demand-backend-tests.mjs";

const left = { "a::needs_an_account": "needs an account" };

describe("the backend's on-demand tests", () => {
  it("are read from the test program's own list", () => {
    const output = "a::one: test\nb::two: test\r\nc::speed: benchmark\n\n2 tests, 1 benchmarks\n";
    expect(listedTests(output)).toEqual(["a::one", "b::two"]);
  });

  it("all run but the ones named with a reason", () => {
    expect(selectOnDemandTests(["a::needs_an_account", "a::one", "b::two"], left)).toEqual(["a::one", "b::two"]);
    for (const reason of Object.values(NOT_IN_THE_NIGHTLY)) expect(reason).toMatch(/\w+ \w+/);
  });

  it("stop the run when a name left out is no longer a test, or none is left", () => {
    expect(() => selectOnDemandTests(["a::one"], left)).toThrow("a::needs_an_account");
    expect(() => selectOnDemandTests(["a::needs_an_account"], left)).toThrow("no on-demand test");
  });

  it("stop the run when two test programs have a test of the same name", () => {
    expect(() => selectOnDemandTests(["a::needs_an_account", "a::one", "a::one"], left)).toThrow("a::one");
  });
});
