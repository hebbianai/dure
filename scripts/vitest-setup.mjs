// Loaded before every vitest script test (vitest.config.ts).
import { expect } from "vitest";

// toEqual walks a Buffer byte by byte, over 3 seconds a MiB on a CI machine, and
// several suites compare whole binaries. Two Buffers are equal when their bytes are.
expect.addEqualityTesters([
  (actual, expected) =>
    Buffer.isBuffer(actual) && Buffer.isBuffer(expected) ? actual.equals(expected) : undefined,
]);
