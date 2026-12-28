// @vitest-environment jsdom

import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  MergedTierReconcileIntent,
  TierReconcileIntent,
} from "@/lib/workspace/performance/tierReconcileScheduler";

vi.mock("@/components/workspace/Workspace", () => ({
  Workspace: ({
    desktopId,
    active,
    frozen,
  }: {
    desktopId: string;
    active: boolean;
    frozen?: boolean;
  }) => (
    <div
      data-testid={`workspace-${desktopId}`}
      data-active={String(active)}
      data-frozen={String(Boolean(frozen))}
    />
  ),
}));

vi.mock("@/components/workspace/UnopenedSpaceWatches", () => ({
  UnopenedSpaceWatches: ({ mounted }: { mounted: readonly string[] }) => (
    <div data-testid="unopened-watches">{mounted.join()}</div>
  ),
}));

vi.mock("@/lib/workspace/performance/workspaceHardwareProfile", () => ({
  readSystemHardwareProfile: async () => ({
    logicalCores: 16,
    physicalMemoryBytes: 64 * 1024 ** 3,
  }),
  mergeWorkspaceHardwareProfiles: (
    browser: Record<string, unknown>,
    native: Record<string, unknown> | null,
  ) => ({ ...browser, ...native }),
}));

vi.mock("@/lib/workspace/performance/tierReconcileScheduler", async (importOriginal) => {
  const actual = await importOriginal<
    typeof import("@/lib/workspace/performance/tierReconcileScheduler")
  >();
  class ImmediateTierReconcileScheduler {
    constructor(
      private readonly run: (
        intent: MergedTierReconcileIntent,
      ) => void,
    ) {}

    request(intent: TierReconcileIntent) {
      this.run({
        resourceChange: intent.resourceChange ?? false,
        warmCandidates: [...(intent.warmCandidates ?? [])],
        retainCandidates: [...(intent.retainCandidates ?? [])],
        protectedWarmFromCurrent: intent.protectedWarmFromCurrent ?? false,
      });
    }

    dispose() {}
  }
  return {
    ...actual,
    TierReconcileScheduler: ImmediateTierReconcileScheduler,
  };
});

vi.mock("@/lib/workspace/window/windows", () => ({
  DURABLE_STORE_REHYDRATED_EVENT: "dure:test-store-rehydrated",
}));

import { WorkspaceDeck } from "@/components/workspace/WorkspaceDeck";
import {
  SPACE_WAKE_MS,
  SPACES_REST_DELAY_MS,
  wakeRestingSpace,
} from "@/lib/workspace/desktop/spacesRest";
import {
  hintDesktopPrewarm,
  requestDesktopPrewarm,
} from "@/lib/workspace/desktop/desktopPrewarm";
import { useStore } from "@/store";

const spaces = [
  { id: "active", name: "Active" },
  { id: "neighbor", name: "Neighbor" },
  { id: "far", name: "Far" },
];

describe("WorkspaceDeck speculative prewarm", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    useStore.setState({ layouts: {} });
  });

  afterEach(() => {
    cleanup();
    vi.clearAllTimers();
    vi.useRealTimers();
  });

  it("does not construct an unseen non-neighbor workspace during idle time", async () => {
    render(<WorkspaceDeck spaces={spaces} activeSpaceId="active" />);

    expect(screen.getByTestId("workspace-active")).toBeTruthy();
    expect(screen.queryByTestId("workspace-far")).toBeNull();

    await act(async () => {
      await Promise.resolve();
      await vi.advanceTimersByTimeAsync(5_000);
    });

    expect(screen.queryByTestId("workspace-far")).toBeNull();
    // Its terminals are followed without it.
    expect(
      screen.getByTestId("unopened-watches").textContent?.split(",").sort(),
    ).toEqual(["active", "neighbor"]);
  });
});

describe("WorkspaceDeck with every place taken", () => {
  const many = Array.from({ length: 16 }, (_, index) => ({
    id: `full-${index}`,
    name: `Full ${index}`,
  }));
  const mounted = () =>
    many.filter(({ id }) => screen.queryByTestId(`workspace-${id}`)).length;

  beforeEach(() => {
    vi.useFakeTimers();
    useStore.setState({ layouts: {} });
  });

  afterEach(() => {
    cleanup();
    vi.clearAllTimers();
    vi.useRealTimers();
  });

  it("mounts a Space that a request names, and not one a hint names", async () => {
    const settle = () =>
      act(async () => {
        await Promise.resolve();
        await vi.advanceTimersByTimeAsync(5_000);
      });
    const deck = render(<WorkspaceDeck spaces={many} activeSpaceId="full-0" />);
    for (let index = 1; index < 14; index += 1) {
      deck.rerender(<WorkspaceDeck spaces={many} activeSpaceId={`full-${index}`} />);
      await settle();
    }
    deck.rerender(<WorkspaceDeck spaces={many} activeSpaceId="full-6" />);
    await settle();
    const places = mounted();
    expect(screen.queryByTestId("workspace-full-0")).toBeNull();

    act(() => hintDesktopPrewarm("full-0"));
    await settle();
    expect(screen.queryByTestId("workspace-full-0")).toBeNull();

    act(() => requestDesktopPrewarm("full-0"));
    await settle();
    expect(screen.getByTestId("workspace-full-0").dataset.active).toBe("false");
    expect(screen.getByTestId("workspace-full-6").dataset.active).toBe("true");
    expect(mounted()).toBeLessThanOrEqual(places);
  });
});

describe("WorkspaceDeck and a Space that lives in its own window", () => {
  const moved = { id: "moved", name: "Moved", kind: "popout" as const, originSpaceId: "active" };

  beforeEach(() => {
    vi.useFakeTimers();
    useStore.setState({ layouts: {} });
  });

  afterEach(() => {
    cleanup();
    vi.clearAllTimers();
    vi.useRealTimers();
  });

  it("does not take a popout Space for a neighbour, and warms the next Space of this window instead", async () => {
    render(
      <WorkspaceDeck
        spaces={[spaces[0], moved, spaces[1], spaces[2]]}
        activeSpaceId="active"
      />,
    );

    await act(async () => {
      await Promise.resolve();
      await vi.advanceTimersByTimeAsync(5_000);
    });

    expect(screen.getByTestId("workspace-active")).toBeTruthy();
    expect(screen.queryByTestId("workspace-moved")).toBeNull();
    expect(screen.getByTestId("workspace-neighbor")).toBeTruthy();
    expect(screen.queryByTestId("workspace-far")).toBeNull();
  });

  it("still mounts a popout Space that a request names, as a pane lookup by its id does", async () => {
    render(<WorkspaceDeck spaces={[spaces[0], moved]} activeSpaceId="active" />);
    await act(async () => {
      await Promise.resolve();
      await vi.advanceTimersByTimeAsync(5_000);
    });
    expect(screen.queryByTestId("workspace-moved")).toBeNull();

    await act(async () => {
      requestDesktopPrewarm("moved");
      await vi.advanceTimersByTimeAsync(5_000);
    });

    expect(screen.getByTestId("workspace-moved").dataset.active).toBe("false");
  });
});

describe("WorkspaceDeck behind the Work view", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    useStore.setState({ layouts: {} });
  });

  afterEach(() => {
    cleanup();
    vi.clearAllTimers();
    vi.useRealTimers();
  });

  const shell = () => screen.getByTestId("workspace-active");
  const pass = (ms: number) =>
    act(async () => {
      await Promise.resolve();
      await vi.advanceTimersByTimeAsync(ms);
    });

  it("keeps the active Space mounted, and lets go of every terminal once Work stays in front", async () => {
    const view = render(<WorkspaceDeck spaces={spaces} activeSpaceId="active" />);
    expect(shell().dataset.active).toBe("true");

    view.rerender(
      <WorkspaceDeck spaces={spaces} activeSpaceId="active" occluded />,
    );
    await pass(SPACES_REST_DELAY_MS - 1_000);
    expect(shell().dataset.active).toBe("false");
    expect(shell().dataset.frozen).toBe("false");

    await pass(1_000);
    const mounted = screen.getAllByTestId(/^workspace-/);
    expect(mounted.length).toBeGreaterThan(1);
    for (const space of mounted) expect(space.dataset.frozen).toBe("true");

    view.rerender(<WorkspaceDeck spaces={spaces} activeSpaceId="active" />);
    expect(shell().dataset.active).toBe("true");
    expect(shell().dataset.frozen).toBe("false");
  });

  it("keeps the terminals through a short look at Work", async () => {
    const view = render(<WorkspaceDeck spaces={spaces} activeSpaceId="active" />);
    for (let look = 0; look < 3; look++) {
      view.rerender(<WorkspaceDeck spaces={spaces} activeSpaceId="active" occluded />);
      await pass(SPACES_REST_DELAY_MS - 1_000);
      expect(shell().dataset.frozen).toBe("false");
      view.rerender(<WorkspaceDeck spaces={spaces} activeSpaceId="active" />);
      await pass(1_000);
    }
  });

  it("attaches no terminal in a window that opens on Work", () => {
    render(<WorkspaceDeck spaces={spaces} activeSpaceId="active" occluded />);
    expect(shell().dataset.frozen).toBe("true");
  });

  it("wakes only the Space a pane command names, and lets it rest again", async () => {
    render(<WorkspaceDeck spaces={spaces} activeSpaceId="active" occluded />);
    await pass(0);
    const neighbor = () => screen.getByTestId("workspace-neighbor");

    act(() => expect(wakeRestingSpace("active")).toBe(true));
    expect(shell().dataset.frozen).toBe("false");
    expect(shell().dataset.active).toBe("false");
    expect(neighbor().dataset.frozen).toBe("true");

    // A second command counts the time anew.
    await pass(SPACE_WAKE_MS - 1_000);
    act(() => expect(wakeRestingSpace("active")).toBe(true));
    await pass(SPACE_WAKE_MS - 1_000);
    expect(shell().dataset.frozen).toBe("false");
    await pass(1_000);
    expect(shell().dataset.frozen).toBe("true");
  });

  it("has nothing to wake in a Space that is on screen", () => {
    render(<WorkspaceDeck spaces={spaces} activeSpaceId="active" />);
    expect(wakeRestingSpace("active")).toBe(false);
  });
});
