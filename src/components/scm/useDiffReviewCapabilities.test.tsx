// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useDiffReviewCapabilities } from "@/components/scm/useDiffReviewCapabilities";
import {
  standaloneDiffKey,
  type StandaloneDiffSource,
} from "@/lib/scm/review/diffReviewCapability";
import { useStore } from "@/store";
import type { SshHostConfig } from "@/types";

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: invokeMock,
}));

const local = (cwd: string): StandaloneDiffSource => ({ cwd });

/** The hook as the Spaces list uses it: each source's row has a menu whose
 *  opening calls `probe`. */
function Harness({ sources }: { readonly sources: readonly StandaloneDiffSource[] }) {
  const { capabilities, probe } = useDiffReviewCapabilities(sources);
  return (
    <>
      <output data-testid="capabilities">
        {JSON.stringify([...capabilities.entries()])}
      </output>
      {sources.map((source) => (
        <button
          key={standaloneDiffKey(source)}
          type="button"
          onClick={() => void probe(source)}
        >
          {`menu ${standaloneDiffKey(source)}`}
        </button>
      ))}
    </>
  );
}

const answers = () =>
  Object.fromEntries(
    JSON.parse(screen.getByTestId("capabilities").textContent ?? "[]"),
  );

afterEach(() => {
  cleanup();
  invokeMock.mockReset();
});

describe("useDiffReviewCapabilities", () => {
  it("publishes exact-cwd Git and non-Git outcomes", async () => {
    invokeMock.mockImplementation(
      async (_command: string, input: { path: string }) =>
        input.path === "/hook/repo-one/subdir"
          ? { code: 0, stdout: "/hook/repo-one\n", stderr: "" }
          : { code: 128, stdout: "", stderr: "not a repository" },
    );

    render(
      <Harness
        sources={[local("/hook/repo-one/subdir"), local("/hook/non-repo-one")]}
      />,
    );

    await waitFor(() => {
      expect(screen.getByTestId("capabilities").textContent).toBe(
        JSON.stringify([
          [
            standaloneDiffKey(local("/hook/repo-one/subdir")),
            { status: "available", worktreePath: "/hook/repo-one" },
          ],
          [standaloneDiffKey(local("/hook/non-repo-one")), { status: "unavailable" }],
        ]),
      );
    });
    expect(invokeMock).toHaveBeenCalledWith("git_exec", {
      path: "/hook/repo-one/subdir",
      args: ["rev-parse", "--path-format=absolute", "--show-toplevel"],
    });
  });

  it("does not publish a late result after the observed cwd changes", async () => {
    let resolveOld:
      | ((value: { code: number; stdout: string; stderr: string }) => void)
      | undefined;
    invokeMock.mockImplementation(
      (_command: string, input: { path: string }) => {
        if (input.path === "/hook/old-two") {
          return new Promise((resolve) => {
            resolveOld = resolve;
          });
        }
        return Promise.resolve({
          code: 128,
          stdout: "",
          stderr: "not a repository",
        });
      },
    );

    const view = render(<Harness sources={[local("/hook/old-two")]} />);
    view.rerender(<Harness sources={[local("/hook/new-two")]} />);

    await waitFor(() => {
      expect(screen.getByTestId("capabilities").textContent).toBe(
        JSON.stringify([
          [standaloneDiffKey(local("/hook/new-two")), { status: "unavailable" }],
        ]),
      );
    });

    await act(async () => {
      resolveOld?.({
        code: 0,
        stdout: "/hook/old-two\n",
        stderr: "",
      });
    });

    expect(screen.getByTestId("capabilities").textContent).toBe(
      JSON.stringify([
        [standaloneDiffKey(local("/hook/new-two")), { status: "unavailable" }],
      ]),
    );
  });

  it("asks no SSH Host while listing, and asks the Host when the remote row's menu opens", async () => {
    useStore.setState({
      sshHosts: [
        {
          id: "host-hook",
          name: "Build box",
          host: "build.example",
          port: 22,
          user: "dev",
          auth: "key",
        } as SshHostConfig,
      ],
    });
    invokeMock.mockImplementation(async (command: string) =>
      command === "ssh_exec_once"
        ? { code: 0, stdout: "/hook/shared\n", stderr: "" }
        : { code: 128, stdout: "", stderr: "not a repository" },
    );
    const remote = { cwd: "/hook/shared/src", hostId: "host-hook" };
    const sshCalls = () =>
      invokeMock.mock.calls.filter(([command]) => command === "ssh_exec_once");

    render(<Harness sources={[remote, local("/hook/shared/src")]} />);

    // Listing probes the local folder only: no SSH call in the background.
    await waitFor(() =>
      expect(answers()).toEqual({
        [standaloneDiffKey(local("/hook/shared/src"))]: { status: "unavailable" },
      }),
    );
    expect(sshCalls()).toHaveLength(0);

    fireEvent.click(
      screen.getByRole("button", { name: `menu ${standaloneDiffKey(remote)}` }),
    );

    // The remote answer joins the map under its own key; the local one stays.
    await waitFor(() =>
      expect(answers()).toEqual({
        [standaloneDiffKey(remote)]: {
          status: "available",
          worktreePath: "/hook/shared",
        },
        [standaloneDiffKey(local("/hook/shared/src"))]: { status: "unavailable" },
      }),
    );
    expect(sshCalls()).toHaveLength(1);
    expect(sshCalls()[0]?.[1]).toMatchObject({
      opts: { host: "build.example", user: "dev" },
      cmd: expect.stringContaining(" dure-diff-review-root '/hook/shared/src'"),
    });
    // A one-line answer: the route's own budget, not a review read's.
    expect(sshCalls()[0]?.[1]).not.toHaveProperty("budget");
  });
});
