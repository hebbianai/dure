import { describe, expect, test } from "vitest";
import {
  guardianFaultEnvironmentForPhase,
  isRuntimeProcess,
  unexpectedRuntimePids,
} from "./hmux-test-guardian-fault-matrix.mjs";

describe("Hmux guardian fault matrix", () => {
  test("forces the owner-loss cleanup handoff only during the test body", () => {
    expect(guardianFaultEnvironmentForPhase("test_body")).toEqual({
      DURE_HMUX_FAULT_WRITE_BODY_MARKER: "1",
      DURE_QA_TEST_OWNER_LOSS_TERMINATION_FAILURE: "1",
    });
    expect(
      guardianFaultEnvironmentForPhase("host_ready_published"),
    ).toEqual({});
  });

  test("on Linux counts only the runtime's own program, and skips processes it cannot read", () => {
    const runtime = "/checkout/hmux/target/x86_64-unknown-linux-musl/debug/hmux-runtime";
    const failing = (code) => () => {
      throw Object.assign(new Error(code), { code });
    };
    const linux = (readExecutable) => ({ platform: "linux", readExecutable });
    expect(isRuntimeProcess({ command: "hmux-runtime", pid: 7 }, runtime, linux(() => runtime))).toBe(true);
    expect(isRuntimeProcess({ command: "hmux-runtime", pid: 7 }, runtime, linux(() => "/usr/bin/sleep"))).toBe(false);
    for (const code of ["EACCES", "EPERM", "ENOENT", "ESRCH"]) {
      expect(isRuntimeProcess({ command: "systemd", pid: 1 }, runtime, linux(failing(code)))).toBe(false);
    }
    expect(() => isRuntimeProcess({ command: "x", pid: 1 }, runtime, linux(failing("EIO")))).toThrow("EIO");
    expect(isRuntimeProcess({ command: runtime, pid: 7 }, runtime, { platform: "darwin" })).toBe(true);
    expect(isRuntimeProcess({ command: "hmux-runtime", pid: 7 }, runtime, { platform: "darwin" })).toBe(false);
  });

  test("allows baseline runtimes to exit but rejects newly stranded runtimes", () => {
    expect(unexpectedRuntimePids([11, 22], [22])).toEqual([]);
    expect(unexpectedRuntimePids([11, 22], [22, 33])).toEqual([33]);
  });
});
