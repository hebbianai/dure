import { expect, it } from "vitest";
import { PROCESS_TEST_TIMEOUT_MS } from "../../scripts/lib/process-test-timeout.mjs";
import { allowProcessTestTime } from "./processTests";

allowProcessTestTime();

it("gives each test declared after it the limit of a script test", ({ task }) => {
	expect(task.timeout).toBe(PROCESS_TEST_TIMEOUT_MS);
});
