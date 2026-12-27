import { vi } from "vitest";
import { PROCESS_TEST_TIMEOUT_MS } from "../../scripts/lib/process-test-timeout.mjs";

/**
 * How long a test waits for one program it starts before it gives the program
 * up: half the test's own limit, so a program that never ends fails its test
 * with what it printed, and not at the limit with nothing.
 */
export const PROCESS_TEST_CHILD_TIMEOUT_MS = PROCESS_TEST_TIMEOUT_MS / 2;

/**
 * Says that this file's tests build real git repositories or start node, so
 * they run under the limit of the script tests, which start programs too, and
 * not under the 5 seconds of a unit test. Measured for #3640: a git command
 * that takes 30 ms alone takes a second on a machine busy with other work, and
 * one test runs ten or more of them.
 *
 * Call it at the top of the file: a test and a hook take the limit in force
 * where they are declared.
 */
export function allowProcessTestTime(): void {
	vi.setConfig({
		testTimeout: PROCESS_TEST_TIMEOUT_MS,
		hookTimeout: PROCESS_TEST_TIMEOUT_MS,
	});
}
