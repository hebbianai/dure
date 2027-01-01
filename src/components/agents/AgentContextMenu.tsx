import { useState, type ReactNode } from "react";
import { message as messageDialog } from "@tauri-apps/plugin-dialog";
import { PencilLine } from "lucide-react";
import { t } from "@/lib/i18n";
import { PROVIDERS, type Agent, type Provider } from "@/types";
import { ProviderGlyph } from "@/components/agents/ProviderLogo";
import { useAvailableProviders } from "@/lib/agents/agentInstalls";
import { forkAgent } from "@/lib/agents/fork";
import { serverStartFailure } from "@/lib/agents/serverStartFailure";
import { providerForkInheritsConversation } from "@/lib/agents/providerForkCapability";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuLabel,
  ContextMenuTrigger,
} from "@/components/ui/context-menu";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { AgentRenameDialog } from "@/components/agents/AgentRenameDialog";
import { AgentFollowChecksItem } from "@/components/agents/AgentFollowChecksItem";
import { AgentKeepAwakeItem } from "@/components/agents/AgentKeepAwakeItem";
import { AgentRestartItem } from "@/components/agents/AgentRestartItem";
import { agentDisplayName } from "@/lib/agents/agentDisplayName";

export type AgentForkPresenter = (forkedAgent: Agent) => void | Promise<void>;

/** The toolbar and the pane menu present forks in the owning desktop. */
export function useAgentFork(agent: Agent, presentFork: AgentForkPresenter) {
  const [busy, setBusy] = useState(false);

  const fork = async (provider: Provider) => {
    if (busy) return;
    setBusy(true);
    try {
      let forked: Agent;
      try {
        forked = await forkAgent(agent.id, provider);
      } catch (e) {
        await messageDialog(t("common.forkFailed", { e: serverStartFailure(e) ?? String(e) }), {
          kind: "error",
        });
        return;
      }
      try {
        await presentFork(forked);
      } catch {
        await messageDialog(
          t("workspace.agentWindow.forkPresentationFailed"),
          { kind: "error" },
        );
      }
    } finally {
      setBusy(false);
    }
  };
  return { fork, busy };
}

export function AgentForkChoices({ agent, dropdown, busy, onFork, heading = true }: {
  agent: Agent;
  dropdown: boolean;
  busy: boolean;
  onFork: (provider: Provider) => void;
  heading?: boolean;
}) {
  const Label = dropdown ? DropdownMenuLabel : ContextMenuLabel;
  const Item = dropdown ? DropdownMenuItem : ContextMenuItem;
  const providers = useAvailableProviders(agent);
  if (!providers.length) return null;
  return (
    <>
      {heading && dropdown && <DropdownMenuSeparator />}
      {heading && <Label>{t("common.sessionForkNewWorktree")}</Label>}
      {providers.map((p) => (
        <Item key={p} disabled={busy} onSelect={() => onFork(p)}>
          <ProviderGlyph provider={p} />
          <span className="text-xs whitespace-normal">
            {t("agents.fork.toLabel", { label: PROVIDERS[p].label })}
            <span className="text-muted-foreground">
              {providerForkInheritsConversation(agent.provider, p)
                ? ` · ${t("common.conversationFork")}`
                : ` · ${t("common.newConversation")}`}
            </span>
          </span>
        </Item>
      ))}
    </>
  );
}

export interface AgentContextMenuStandardSlots {
  readonly label: ReactNode;
  readonly renameAndRestart: ReactNode;
  readonly forkItems: ReactNode;
}

function AgentContextMenuBody({
  agent,
  dropdown,
  busy,
  onFork,
  onRename,
  lead,
  more,
  footer,
  renderBody,
}: {
  agent: Agent;
  dropdown: boolean;
  busy: boolean;
  onFork: (provider: Provider) => void;
  onRename: () => void;
  lead?: ReactNode;
  more?: ReactNode;
  footer?: ReactNode;
  renderBody?: (slots: AgentContextMenuStandardSlots) => ReactNode;
}) {
  const Label = dropdown ? DropdownMenuLabel : ContextMenuLabel;
  const Item = dropdown ? DropdownMenuItem : ContextMenuItem;

  const label = !dropdown ? <Label>{agentDisplayName(agent)}</Label> : null;
  const renameAndRestart = (
    <>
      <Item onSelect={onRename}>
        <PencilLine /> {t("common.agentRename.menu")}
      </Item>
      <AgentRestartItem agent={agent} Item={Item} />
    </>
  );
  const forkItems = <AgentForkChoices agent={agent} dropdown={dropdown} busy={busy} onFork={onFork} />;

  if (renderBody) {
    return <>{renderBody({ label, renameAndRestart, forkItems })}</>;
  }

  return (
    <>
      {label}
      {lead}
      {renameAndRestart}
      {more ?? (
        <>
          <AgentKeepAwakeItem agent={agent} Item={Item} />
          <AgentFollowChecksItem agent={agent} Item={Item} />
        </>
      )}
      {forkItems}
      {footer}
    </>
  );
}

/** 에이전트 우클릭 메뉴 — 새 worktree를 만들고, 검증된 provider-native
 *  fork adapter가 있을 때만 최신 대화를 독립적으로 분기한다. */
export function AgentContextMenu({
  agent,
  children,
  presentFork,
  lead,
  more,
  footer,
  renderBody,
  dropdown = false,
}: {
  agent: Agent;
  children: ReactNode;
  presentFork: AgentForkPresenter;
  /** A button opens a dropdown. Other surfaces use a context menu. */
  dropdown?: boolean;
  /** The one action the surface leads with, before Rename. */
  lead?: ReactNode;
  /** Matching menu items after Rename, before the fork entries. They place
   * "Keep awake" among their own toggles. */
  more?: ReactNode;
  /** Actions kept separate from the fork providers at the bottom. */
  footer?: ReactNode;
  /** Lazily rendered only while the menu is open, avoiding idle hooks on closed rows. */
  renderBody?: (slots: AgentContextMenuStandardSlots) => ReactNode;
}) {
  const Menu = dropdown ? DropdownMenu : ContextMenu;
  const Trigger = dropdown ? DropdownMenuTrigger : ContextMenuTrigger;
  const Content = dropdown ? DropdownMenuContent : ContextMenuContent;
  const { fork, busy } = useAgentFork(agent, presentFork);
  const [open, setOpen] = useState(false);
  const [renameOpen, setRenameOpen] = useState(false);

  return (
    <>
      <Menu onOpenChange={setOpen}>
        <Trigger asChild>{children}</Trigger>
        {/* As wide as its longest entry: what a fork takes with it is never cut. */}
        <Content className={dropdown ? "w-max min-w-60 max-w-[calc(100vw-1rem)]" : "min-w-60"}>
          {open && (
            <AgentContextMenuBody
              agent={agent}
              dropdown={dropdown}
              busy={busy}
              onFork={fork}
              onRename={() => window.setTimeout(() => setRenameOpen(true), 0)}
              lead={lead}
              more={more}
              footer={footer}
              renderBody={renderBody}
            />
          )}
        </Content>
      </Menu>
      {renameOpen && (
        <AgentRenameDialog agent={agent} open={renameOpen} onOpenChange={setRenameOpen} />
      )}
    </>
  );
}
