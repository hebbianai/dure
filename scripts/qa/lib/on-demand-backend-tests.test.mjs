import { describe, expect, it } from "vitest";
import { listedTests, NOT_IN_THE_NIGHTLY, parsePart, selectOnDemandTests } from "./on-demand-backend-tests.mjs";

const left = { "a::needs_an_account": "needs an account" };
const listed = ["a::needs_an_account", "a::one", "b::two", "b::three"];

describe("the backend's on-demand tests", () => {
  it("are read from the test program's own list", () => {
    const output = "a::one: test\nb::two: test\r\nc::speed: benchmark\n\n2 tests, 1 benchmarks\n";
    expect(listedTests(output)).toEqual(["a::one", "b::two"]);
  });

  it("run whole, but for the ones named with a reason", () => {
    expect(selectOnDemandTests(listed, parsePart(undefined), left)).toEqual(["a::one", "b::two", "b::three"]);
    for (const reason of Object.values(NOT_IN_THE_NIGHTLY)) expect(reason).toMatch(/\w+ \w+/);
  });

  it("run once each across the parts", () => {
    const parts = ["--part=1/2", "--part=2/2"].map((part) => selectOnDemandTests(listed, parsePart(part), left));
    expect(parts).toEqual([["a::one", "b::three"], ["b::two"]]);
  });

  it("stop the run when a name left out is no longer a test, or a part has none", () => {
    expect(() => selectOnDemandTests(["a::one"], parsePart(undefined), left)).toThrow("a::needs_an_account");
    expect(() => selectOnDemandTests(listed, parsePart("--part=4/4"), left)).toThrow("part 4/4 has no on-demand test");
  });

  it("refuse a part that is none", () => {
    for (const part of ["--part=0/2", "--part=3/2", "--part=1", "1/2"]) expect(() => parsePart(part)).toThrow("--part=<n>/<count>");
  });
});
