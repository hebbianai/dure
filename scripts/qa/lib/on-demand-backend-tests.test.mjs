import { describe, expect, it } from "vitest";
import { LIBRARIES, NOT_IN_THE_NIGHTLY, RETIREMENT_TESTS, selectOnDemandTests, smokeLibraries } from "./on-demand-backend-tests.mjs";

const left = { "a::needs_an_account": "needs an account" };
const providers = { live_one_: "one-conformance.mjs" };
const live = "a::live_one_answers";
const select = (listed, controlPlane = [live]) => selectOnDemandTests(listed, controlPlane, left, providers);

describe("the backend's on-demand tests", () => {
  it("builds just the owning library for a named smoke and both for shared fragments", () => {
    expect(smokeLibraries("--all")).toEqual(LIBRARIES);
    expect(smokeLibraries("native_run_rehost_uses_real_hmux")).toEqual(["dure-control-plane"]);
    expect(smokeLibraries("recovery_tests::")).toEqual(["dure-control-plane", "dure-provider-runtime"]);
    expect(RETIREMENT_TESTS).toHaveLength(8);
    for (const name of RETIREMENT_TESTS) {
      expect(smokeLibraries(name)).toEqual(["dure-provider-runtime"]);
      expect(smokeLibraries(name.split("::").at(-1))).toEqual(["dure-provider-runtime"]);
    }
  });

  it("rejects a prebuilt control-plane binary when it would silently skip another library", () => {
    expect(smokeLibraries("native_close_", "binary")).toEqual(["dure-control-plane"]);
    for (const filter of ["--all", "recovery_tests::", ...RETIREMENT_TESTS]) {
      expect(() => smokeLibraries(filter, "binary")).toThrow("DURE_QA_CONTROL_PLANE_TEST_BINARY");
    }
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
