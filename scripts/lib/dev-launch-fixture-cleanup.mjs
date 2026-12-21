import { boundedDevLaunchFixtureOutcome } from "./dev-launch-test-support.mjs";

export const FIXTURE_READINESS_TIMEOUT_MS = 20_000;

export async function finishDevLaunchFixtureRunner(
  { child, completed, processGroupId },
  { requestStop, timeoutMs = 5_000 } = {},
) {
  const wait = (phase) => boundedDevLaunchFixtureOutcome(completed, {
    label: `fixture runner exit ${phase}`,
    timeoutMs,
  });
  let failure;
  try {
    if (requestStop?.()) return await wait("after its stop marker");
  } catch (error) {
    failure = error;
  }
  for (const signal of ["SIGTERM", "SIGKILL"]) {
    if (child.exitCode === null && child.signalCode === null) {
      try {
        // Only detached children record a group, at spawn. Never signal the
        // test runner's inherited process group or discover one by name.
        if (processGroupId !== undefined) {
          if (processGroupId !== child.pid || processGroupId <= 0) {
            throw new Error("fixture runner has no recorded child process group");
          }
          process.kill(-processGroupId, signal);
        } else {
          child.kill(signal);
        }
      } catch (error) {
        if (error?.code !== "ESRCH") throw error;
      }
    }
    let result;
    try {
      result = await wait(`after ${signal}`);
    } catch (error) {
      if (signal === "SIGKILL") throw error;
      failure ??= error;
      continue;
    }
    if (failure) throw failure;
    return result;
  }
}

