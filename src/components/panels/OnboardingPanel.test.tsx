// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import type { IDockviewPanelProps } from "dockview-react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { OnboardingPanel } from "./OnboardingPanel";
const recovery = vi.hoisted(() => ({ pending: false }));
vi.mock("@/lib/onboarding/onboardingImportJournal", () => ({ hasPendingOnboardingImportJournal: () => recovery.pending }));
vi.mock("@/components/onboarding/OnboardingImportPreview", () => ({ OnboardingImportPreview: () => <div>Pending import</div> }));
vi.mock("@/components/work/WorkNewComposer", () => ({ WorkNewComposer: () => <div>Shared New composer</div> }));
afterEach(cleanup);
describe("restored first-run panes", () => {
  it("uses the same New composer after the old first-run form is removed", () => {
    recovery.pending = false;
    render(<OnboardingPanel {...{} as IDockviewPanelProps} />);
    expect(screen.getByText("Shared New composer")).toBeTruthy();
    expect(screen.queryByText("Pending import")).toBeNull();
  });
  it("keeps an unfinished import recoverable without opening a new start", () => {
    recovery.pending = true;
    render(<OnboardingPanel {...{} as IDockviewPanelProps} />);
    expect(screen.getByText("Pending import")).toBeTruthy();
    expect(screen.queryByText("Shared New composer")).toBeNull();
  });
});
