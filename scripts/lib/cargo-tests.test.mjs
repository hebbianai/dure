import { describe, expect, it } from "vitest";
import { builtPrograms, listedTests } from "./cargo-tests.mjs";

describe("what Cargo's tests print", () => {
  it("names each test, and no benchmark or total", () => {
    const output = "a::one: test\nb::two: test\r\nc::speed: benchmark\n\n2 tests, 1 benchmarks\n";
    expect(listedTests(output)).toEqual(["a::one", "b::two"]);
  });

  it("names the programs it built, and nothing else it reports", () => {
    const program = { reason: "compiler-artifact", executable: "/t/program" };
    const events = [{ ...program, executable: null }, { reason: "build-script-executed", out_dir: "/t/out" }, program, { reason: "build-finished" }];
    expect(builtPrograms(`a line that is no message\n${events.map((event) => JSON.stringify(event)).join("\n")}\n`)).toEqual([program]);
  });
});
