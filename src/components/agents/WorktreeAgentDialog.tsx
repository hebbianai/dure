import { draftAt, useComposerDrafts } from "@/lib/team/composerDrafts";
import { NEW_AGENT_DRAFT } from "@/lib/work/newAgentDraft";
import { useEffect } from "react";
import { useWorkNew } from "@/components/work/useWorkNew";
import type { Agent, Provider } from "@/types";

/** Compatibility for existing menu callers; creation now lives in Work. */
export function WorktreeAgentDialog({ host, initialPath, initialProvider, onClose }: {
  desktopId: string;
  host?: { id: string; name: string };
  initialPath?: string;
  initialProvider?: Provider;
  onClose(): void;
  onCreated?(agent: Agent): void;
}) {
  const { show, change, projects } = useWorkNew(false);
  useEffect(() => {
    const draft = draftAt(useComposerDrafts.getState(), NEW_AGENT_DRAFT);
    const kept = Boolean(draft.body || draft.files.length || draft.sending);
    show();
    if (!kept) change({ ...(host ? { hostId: host.id } : {}), ...(initialProvider ? { provider: initialProvider } : {}),
      ...(initialPath ? { projectId: projects.find((project) => project.path === initialPath && project.sshHostId === host?.id)?.id ?? null, folderPath: initialPath } : {}) });
    onClose();
  }, []);
  return null;
}
