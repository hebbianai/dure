import { Popover } from "radix-ui";
import { type ReactNode, useEffect, useState } from "react";
import { AgentUpdateDialog } from "@/components/agents/AgentUpdateDialog";
import {
  AgentUpdateAutomatic,
  AgentUpdateNotice,
  useAgentUpdateCard,
} from "@/components/agents/AgentUpdateNotice";
import { FolderQuestionCorner } from "@/components/agents/FolderQuestionCard";
import { FolderQuestionPhones } from "@/components/agents/FolderQuestionPhones";
import { CornerNotice } from "@/components/common/CornerNotice";
import { FilePath } from "@/components/common/FilePath";
import { UpdateNoticeQueue } from "@/components/common/UpdateNoticeQueue";
import { RestartPreparationNotice } from "@/components/common/RestartPreparationNotice";
import { TelemetryNotice } from "@/components/common/TelemetryNotice";
import { useDocumentVisible } from "@/components/common/useDocumentVisible";
import {
  LowDiskSpaceNotice,
  useLowDiskOffer,
} from "@/components/scm/LowDiskSpaceNotice";
import { PhoneAnswersCorner } from "@/components/settings/PhoneAnswersCard";
import { LocalNetworkNotice } from "@/components/settings/LocalNetworkNotice";
import { SignInExpiryNotice } from "@/components/settings/SignInExpiryNotice";
import { WhatsNewEntries, WhatsNewPopover } from "@/components/common/WhatsNewEntries";
import { WhatsNewList } from "@/components/settings/WhatsNewList";
import { usePhonesToAllow } from "@/components/settings/usePhonesToAllow";
import { useLocalNetworkNotice } from "@/lib/settings/useLocalNetworkNotice";
import { useSignInExpiryNotice } from "@/lib/usage/useSignInExpiryNotice";
import { useOnboardingPending } from "@/components/panels/useOnboardingPanelState";
import { EarlierProjectsCorner } from "@/components/ssh/EarlierProjectsCard";
import {
  SshKeyAskCorner,
  useWaitingSshKeyAsks,
} from "@/components/ssh/SshKeyAskCorner";
import { SshKeyAskPhones } from "@/components/ssh/SshKeyAskPhones";
import { SshRefusalStepsDialog } from "@/components/ssh/SshRefusalStepsDialog";
import { useEarlierProjects } from "@/components/ssh/useEarlierProjects";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { useFolderQuestions } from "@/lib/agents/folderQuestions";
import { useAnsweredDelegations } from "@/lib/workflows/answeredDelegations";
import { t } from "@/lib/i18n";
import {
  claimPaneToasts,
  dismissToast,
  subscribeToast,
  type ToastItem,
  toastsForColumn,
} from "@/lib/toast";
import { type SecretEnd, useSecretEnd, whenShown } from "@/lib/team/direct/secretEnds";
import { clearOfComposers } from "@/lib/ui/composerClearance";
import { useModalOpen } from "@/lib/ui/modalPresence";
import { useAppUpdateReminder } from "@/lib/updates/useAppUpdateReminder";
import { type InstalledLine, useInstalledUpdate } from "@/lib/updates/useInstalledUpdate";
import { useUpdateNoticeSnapshot } from "@/lib/updates/useUpdateNoticeSnapshot";
import { cn } from "@/lib/utils";
import { isMainWindow } from "@/lib/workspace/window/windows";

/** A report's words, its file path set as every other path is. */
function ToastText({ text, path }: ToastItem) {
  const at = path ? text.indexOf(path) : -1;
  if (!path || at < 0) return text;
  return (
    <>
      {text.slice(0, at)}
      <FilePath path={path} />
      {text.slice(at + path.length)}
    </>
  );
}

/** The brief-toast column. `className` places it: the main window puts it
 * inside the workspace `<main>` (absolute, so "centre" is the workspace's
 * centre, not the window's — with the sidebar open a window-centred toast
 * sat half a sidebar to the left; owner call 2026-09-13); a secondary window
 * has no sidebar and lets Toaster fix it to the window. With `paneId` it is
 * a pane's own column: a pane that is seen, and wide enough to show a report
 * whole, mounts one at its bottom edge, and a report made in that pane lands
 * there (owner call 2026-09-13), above the pane's composer where it has one. */
export function BriefToasts({
  className,
  paneId,
}: {
  className: string;
  paneId?: string;
}) {
  const [all, setAll] = useState<readonly ToastItem[]>([]);
  useEffect(() => subscribeToast(setAll), []);
  useEffect(() => (paneId ? claimPaneToasts(paneId) : undefined), [paneId]);
  const toasts = toastsForColumn(paneId, all);
  if (toasts.length === 0) return null;
  return (
    // A brief toast is the one notice component on its floating surface
    // (Alert surface="toast"): the sidebar band's anatomy on the menu's
    // material, since it floats over content it is unrelated to. A
    // failure wears the destructive tone and its glyph; a plain report
    // is neutral (owner call 2026-09-12 — one form for every notice that
    // floats, here or in a pane's corner).
    // Each toast is its own live region — a plain report is polite, a
    // failure asserts (Alert's default for the destructive tone). The
    // column itself carries none, so an error is not announced twice.
    // px-2: the column spans its box edge to edge, so without a gutter a
    // toast as wide as the box touches the pane's rim (owner report
    // 2026-09-13, a report clipped on both sides in a narrow pane).
    <div
      ref={clearOfComposers}
      className={cn(
        "@container/notices pointer-events-none z-[110] flex flex-col items-center gap-2 px-2",
        className,
      )}
    >
      {toasts.map((toast) => {
        const failure = toast.severity === "error";
        return (
          <Alert
            key={toast.id}
            surface="toast"
            tone={failure ? "destructive" : "neutral"}
            role={failure ? "alert" : "status"}
            dismiss={
              failure
                ? { label: t("common.close"), onClick: () => dismissToast(toast.id) }
                : undefined
            }
            action={
              toast.action && (
                <Button
                  size="xs"
                  variant="ghost"
                  className="pointer-events-auto"
                  onClick={() => {
                    dismissToast(toast.id);
                    toast.action?.run();
                  }}
                >
                  {toast.action.label}
                </Button>
              )
            }
            className={cn(
              // 24rem, the update card's width: at 35rem a centred toast
              // reached the bottom-right card on any workspace under
              // ~1370px (owner report 2026-09-13); a fixed, modest width is
              // how two notice regions usually keep out of each other's way.
              // The other half of the cap is the column itself, not the
              // viewport: a pane's column is as wide as that pane, and 80vw
              // let a report grow past a narrow pane and be clipped on both
              // sides (owner report 2026-09-13).
              // A command in a report stands on a line of its own.
              "max-w-[min(100%,24rem)] whitespace-pre-line animate-in duration-[160ms] ease-out fade-in slide-in-from-bottom-2",
              // A failure stays until it is closed, so it takes the
              // pointer: the close control, and text one can select.
              failure && "pointer-events-auto select-text",
            )}
          >
            <ToastText {...toast} />
          </Alert>
        );
      })}
    </div>
  );
}

function SecretEndNotice({ notice }: { notice: SecretEnd }) {
  return (
    <CornerNotice>
      <div ref={whenShown(notice.shown)}>
        <Alert surface="toast" tone="neutral" role="status"
          dismiss={{ label: t("common.close"), onClick: notice.dismiss }}>
          {t("team.secret.stopNotice", { agent: notice.agent })}
        </Alert>
      </div>
    </CornerNotice>
  );
}

/** One small line about Dure's own version: a newer one is ready, or this one
 * was installed. */
function VersionLine({
  line,
  action,
  anchor: Anchor = "div",
}: {
  line: Pick<
    NonNullable<ReturnType<typeof useAppUpdateReminder>>,
    "observe" | "before" | "version" | "after" | "dismiss"
  >;
  action?: ReactNode;
  /** What holds the list that the line opens. */
  anchor?: typeof Popover.Anchor | "div";
}) {
  return (
    <CornerNotice className="w-fit max-w-[min(26rem,calc(100vw-2.5rem))]">
      <Anchor>
        <Alert
          ref={line.observe}
          surface="toast"
          tone="neutral"
          className="gap-2"
          dismiss={{ label: t("common.close"), onClick: line.dismiss }}
          action={action}
        >
          {line.before}<span className="font-medium">{line.version}</span>{line.after}
        </Alert>
      </Anchor>
    </CornerNotice>
  );
}

/** Render one update action at bottom-right, the restart band, and — unless
 * the window places BriefToasts itself — the brief toasts at bottom-centre.
 * Each window root mounts one instance; only the main window publishes updates.
 *
 * Layers, bottom to top: a notice pinned inside a pane sits at z-20 in that
 * pane; a floating card (update, capture) at 100; the brief toasts at 110 so
 * a report is never under a card, and so do the menus and tooltips, which open
 * after it; the restart band at 200 over everything. */
export function Toaster({ brief = true }: { brief?: boolean } = {}) {
  // Held, not dropped, while a modal is up: this notice stays until someone
  // dismisses it, so waiting costs nothing and it comes back the moment the
  // modal closes. Brief toasts below are left alone — they run a 2.5s clock,
  // so hiding one would silently spend it, and a small low-contrast row at the
  // bottom edge is not what pulls the eye off a modal (owner report
  // 2026-09-08: the bright notice card and its white button were).
  const modalOpen = useModalOpen();
  const updates = useUpdateNoticeSnapshot();
  const mainWindow = isMainWindow();
  // What an agent waits on comes first, a server's key and then a folder to
  // trust: until the person answers, that agent stands still, while an update
  // or a setup notice can wait (#3460).
  const keyAsks = useWaitingSshKeyAsks(mainWindow);
  const keyAsk = mainWindow && keyAsks.length > 0;
  const folderQuestions = useFolderQuestions(mainWindow);
  useAnsweredDelegations(folderQuestions);
  const agentWaits = keyAsk || folderQuestions.length > 0;
  // Then a phone that may not answer for the person yet.
  const phonesToAllow = usePhonesToAllow(mainWindow);
  // Then the projects on a server from before Dure recorded trust there (#4448).
  const earlierProjects = useEarlierProjects(mainWindow);
  const trustAsked = phonesToAllow.phones.length > 0 || earlierProjects.waiting.length > 0;
  const interruption = useSecretEnd(mainWindow && !modalOpen && !agentWaits && !trustAsked);
  const personAsked = agentWaits || trustAsked || !!interruption;
  const updateCard = updates.open && !modalOpen && !personAsked;
  // The first-run guide has the corner before the telemetry question does.
  const onboarding = useOnboardingPending();
  // Agents that still run an older Dure come after an update and a filling
  // disk, before the telemetry question (#2694).
  const agentUpdateCard = useAgentUpdateCard();
  const agentUpdate = mainWindow && agentUpdateCard !== null;
  // Finished worktrees to remove on a filling disk outrank the telemetry
  // question; an update outranks both.
  const lowDiskOffer = useLowDiskOffer();
  const lowDisk = mainWindow && lowDiskOffer !== null;
  const signInExpiryNotice = useSignInExpiryNotice(mainWindow);
  const signInExpiry = mainWindow && signInExpiryNotice !== null;
  const localNetworkNotice = useLocalNetworkNotice(mainWindow);
  const localNetwork = mainWindow && localNetworkNotice !== null;
  // Disk pressure, older agents and ending sign-ins can affect work in progress.
  // The optional telemetry question can wait until the person puts them away.
  const visible = useDocumentVisible();
  const covered = modalOpen || updateCard || onboarding || agentUpdate || personAsked || lowDisk || signInExpiry;
  const held = !visible || covered;
  const installedLine = useState<InstalledLine>({ listOpen: false, saidAt: 0 });
  const reminder = useAppUpdateReminder(mainWindow, updates, installedLine[0], { visible, covered });
  // What an update brought, unless a newer version is ready.
  const installed = useInstalledUpdate(mainWindow, { visible, covered, ready: reminder !== null }, installedLine);
  const versionLine = reminder ?? installed.line;
  const versionLineHere = reminder !== null || installed.takesCorner;
  const install = reminder && (
    <Button size="xs" variant="ghost" className="text-meta font-normal" onClick={reminder.run}>
      {reminder.label}
    </Button>
  );
  return (
    <>
      <RestartPreparationNotice />
      {interruption && <SecretEndNotice notice={interruption} />}
      <SshRefusalStepsDialog />
      {updateCard ? (
        <CornerNotice live="polite" className="pointer-events-none">
          <UpdateNoticeQueue notices={updates.notices} />
        </CornerNotice>
      ) : null}
      {mainWindow ? (
        <AgentUpdateNotice
          hidden={
            modalOpen ||
            updateCard ||
            personAsked ||
            lowDisk
          }
        />
      ) : null}
      {mainWindow ? <AgentUpdateDialog /> : null}
      {mainWindow ? <AgentUpdateAutomatic /> : null}
      {mainWindow ? (
        <SshKeyAskCorner
          waiting={keyAsks}
          hidden={modalOpen}
        />
      ) : null}
      {mainWindow ? <SshKeyAskPhones waiting={keyAsks} /> : null}
      {mainWindow ? <FolderQuestionPhones waiting={folderQuestions} /> : null}
      {mainWindow ? (
        <FolderQuestionCorner
          waiting={folderQuestions}
          hidden={modalOpen || keyAsk}
        />
      ) : null}
      {mainWindow ? (
        <PhoneAnswersCorner
          waiting={phonesToAllow.phones}
          hidden={modalOpen || agentWaits}
          onAnswered={phonesToAllow.answered}
          onFailed={phonesToAllow.failed}
        />
      ) : null}
      {mainWindow ? (
        <EarlierProjectsCorner
          waiting={earlierProjects.waiting}
          hidden={modalOpen || agentWaits || phonesToAllow.phones.length > 0}
          onAnswered={earlierProjects.answered}
          onFailed={earlierProjects.read}
        />
      ) : null}
      {mainWindow ? (
        <LowDiskSpaceNotice
          hidden={
            modalOpen ||
            updateCard ||
            personAsked
          }
        />
      ) : null}
      {mainWindow ? (
        <SignInExpiryNotice
          notice={signInExpiryNotice}
          hidden={
            modalOpen ||
            updateCard ||
            personAsked ||
            lowDisk ||
            agentUpdate
          }
        />
      ) : null}
      {mainWindow && (
        <div aria-live={versionLine?.silent ? "off" : "polite"} aria-relevant="additions">
          {reminder?.list ? (
            <WhatsNewPopover
              key="ready-list"
              label={t("platform.whatsNew.title")}
              list={<WhatsNewEntries version={reminder.version} since={reminder.list.since} entries={reminder.list.entries} />}
              stays
              open={reminder.list.open}
              onOpenChange={reminder.list.onOpenChange}
            >
              {(button) => <VersionLine line={reminder} anchor={Popover.Anchor} action={<>{button}{install}</>} />}
            </WhatsNewPopover>
          ) : reminder ? (
            <VersionLine key="ready" line={reminder} action={install} />
          ) : installed.line?.list ? (
            <WhatsNewPopover list={<WhatsNewList version={installed.line.version} />} label={installed.line.label} {...installed.line.list}>
              {(button) => <VersionLine line={installed.line} anchor={Popover.Anchor} action={button} />}
            </WhatsNewPopover>
          ) : (
            installed.line && <VersionLine key="installed" line={installed.line} />
          )}
        </div>
      )}
      {mainWindow ? (
        <LocalNetworkNotice
          notice={localNetworkNotice}
          hidden={held || versionLineHere}
        />
      ) : null}
      {mainWindow && <TelemetryNotice hidden={held || versionLineHere || localNetwork} />}
      {brief ? <BriefToasts className="fixed inset-x-0 bottom-4" /> : null}
    </>
  );
}
