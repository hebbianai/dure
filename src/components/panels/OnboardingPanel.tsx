import type { IDockviewPanelProps } from "dockview-react";
import { OnboardingImportPreview } from "@/components/onboarding/OnboardingImportPreview";
import { WorkNewComposer } from "@/components/work/WorkNewComposer";
import { hasPendingOnboardingImportJournal } from "@/lib/onboarding/onboardingImportJournal";

/** Restored guides keep unfinished imports reachable. New starts use Work. */
export function OnboardingPanel(_props: IDockviewPanelProps) {
  return hasPendingOnboardingImportJournal() ? <OnboardingImportPreview /> : <WorkNewComposer />;
}
