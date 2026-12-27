import { describe, expect, it } from "vitest";
import { howToAskForMacosChecks, MACOS_EVERYWHERE_LABEL, MACOS_LABEL, macosRequest } from "./pull-request-macos-checks.mjs";

describe("asking for the macOS checks on a pull request", () => {
  const notFound = () => Object.assign(new Error("gh failed"), { stderr: "gh: Not Found (HTTP 404)" });
  const request = ({ labels = [], state = "open", everywhere = false, fail = null }) =>
    macosRequest({
      repository: "hebbianai/dure",
      pullRequest: 7,
      api: (route) => {
        if (fail && route.includes(fail)) throw Object.assign(new Error("gh failed"), { stderr: "gh: Server Error (HTTP 502)\n" });
        if (route === "repos/hebbianai/dure/issues/7") return { state, labels: labels.map((name) => ({ name })) };
        if (route === `repos/hebbianai/dure/labels/${encodeURIComponent(MACOS_EVERYWHERE_LABEL)}` && everywhere) return {};
        throw notFound();
      },
    });

  it("takes the label on the pull request, or the switch on the repository", () => {
    expect(request({})).toBeNull();
    // `ci: urgent` only marks a fix: it asks for no check.
    expect(request({ labels: ["bug", "ci: urgent"] })).toBeNull();
    expect(request({ labels: ["bug", "CI: macOS"] })).toContain(`"${MACOS_LABEL}"`);
    expect(request({ everywhere: true })).toContain(`"${MACOS_EVERYWHERE_LABEL}"`);
  });

  it("tells a fork's author to ask, and anyone else how to ask themselves", () => {
    // Only write access can set a label or start a run on a branch here, and a
    // label set after a run started counts only for a new run or a rerun of all jobs.
    const fork = howToAskForMacosChecks({ fromFork: true, workflow: "public-repository.yml" });
    expect(fork).toBe(`ask a maintainer in a comment: they set the label \`${MACOS_LABEL}\`, then re-run all jobs of this run`);
    const branch = howToAskForMacosChecks({ fromFork: false, workflow: "public-repository.yml" });
    expect(branch).toContain(`set the label \`${MACOS_LABEL}\`, then push again or re-run all jobs of this run`);
    expect(branch).toContain("`gh workflow run public-repository.yml --ref <branch>`");
  });

  it("runs them when the labels can't be read", () => {
    expect(request({ fail: "/issues/" })).toBe("its labels could not be read (gh: Server Error (HTTP 502))");
    expect(request({ fail: "/labels/" })).toContain("could not be read");
  });
});
