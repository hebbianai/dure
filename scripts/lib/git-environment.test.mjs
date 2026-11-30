import { expect, test } from "vitest";
import { withoutLocalGitOverrides } from "./git-environment.mjs";

test("drops hook-local Git pointers but preserves authentication variables", () => {
  expect(
    withoutLocalGitOverrides({
      GIT_ASKPASS: "/tmp/askpass",
      GIT_CONFIG_PARAMETERS: "'core.hooksPath'='.githooks'",
      GIT_DIR: "/repo/.git",
      GIT_WORK_TREE: "/repo",
      PATH: "/bin",
    }),
  ).toEqual({
    GIT_ASKPASS: "/tmp/askpass",
    PATH: "/bin",
  });
});
