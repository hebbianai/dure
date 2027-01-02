import { useEffect, useMemo, useRef, useState } from "react";
import { X } from "lucide-react";
import { ConfirmationButton } from "@/components/ui/button";
import { IconButton } from "@/components/ui/icon-button";
import {
  Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle,
} from "@/components/ui/dialog";
import { t } from "@/lib/i18n";
import type { PushWarning } from "@/lib/ipc";
import { shortCommitIds } from "@/lib/scm/commitIds";
import type { PushReview } from "@/lib/scm/desktopGit";
import type { Project } from "@/types";

interface Question {
  warning: PushWarning | null;
  force: boolean;
  changed: boolean;
  checking: boolean;
}

const named = ({ commits, count }: PushWarning) => ({ count, ids: shortCommitIds(commits, count) });

function PushDialog({ warning, force, changed, checking, answer }: Question & {
  answer: (allow: boolean) => void;
}) {
  return (
    <Dialog open onOpenChange={(open) => { if (!open) answer(false); }}>
      <DialogContent showCloseButton={false} className="bg-background sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{force ? t("scm.actions.forcePush.title") : t("scm.push.title")}</DialogTitle>
          <DialogDescription asChild>
            <div className="space-y-2 leading-relaxed">
              {force && <p>{t("scm.actions.forcePush.confirm")}</p>}
              {checking && <p role="status">{t("scm.push.checking")}</p>}
              {warning && (
                <>
                  {changed && <p>{t("scm.push.changed")}</p>}
                  <p className="text-foreground">
                    {warning.historyUnchecked
                      ? t(warning.count === 1 ? "scm.push.uncheckedOne" : "scm.push.uncheckedMany", named(warning))
                      : t(warning.count === 1 ? "scm.push.one" : "scm.push.many", named(warning))}
                  </p>
                  <p>
                    {t(warning.visibility === "unknown"
                      ? "scm.push.unknown"
                      : warning.historyUnchecked ? "scm.push.uncheckedPublic" : "scm.push.public")}
                  </p>
                  <p>{t("scm.push.next")}</p>
                </>
              )}
            </div>
          </DialogDescription>
        </DialogHeader>
        <DialogFooter>
          <ConfirmationButton variant="glass" onClick={() => answer(false)}>{t("common.cancel")}</ConfirmationButton>
          <ConfirmationButton variant="destructive" disabled={checking} onClick={() => answer(true)}>
            {t(!warning ? "scm.actions.forcePush.title" : force ? "scm.push.forceAnyway" : "scm.push.anyway")}
          </ConfirmationButton>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

function InternalPushNotice({ warning, dismiss }: { warning: PushWarning; dismiss: () => void }) {
  return (
    <div role="status" className="flex items-start gap-2 px-4 py-2 text-xs text-status-warn">
      <p>{t(warning.count === 1 ? "scm.push.internalOne" : "scm.push.internalMany", named(warning))}</p>
      <IconButton title={t("common.close")} onClick={dismiss}><X /></IconButton>
    </div>
  );
}

/** Keep the question in the pane, outside the menu that closes on selection.
 * Leaving the repository cancels a pending question. */
export function usePushReview(project: Project | undefined) {
  const [question, setQuestion] = useState<Question | null>(null);
  const [notice, setNotice] = useState<PushWarning | null>(null);
  const checkout = JSON.stringify([project?.path, project?.sshHostId]);
  const active = useRef<string | null>(null);
  const pending = useRef<((allow: boolean) => void) | null>(null);
  useEffect(() => {
    active.current = checkout;
    setNotice(null);
    setQuestion(null);
    return () => {
      active.current = null;
      pending.current?.(false);
      pending.current = null;
    };
  }, [checkout]);
  const review = useMemo<PushReview>(() => ({
    ask: (warning, force, changed) => new Promise((resolve) => {
      if (active.current !== checkout) return resolve(false);
      pending.current?.(false);
      pending.current = resolve;
      function show(result: PushWarning | null, checking = false) {
        // A cancelled or superseded check must not reopen the dialog.
        if (pending.current !== resolve) return;
        const warning = result?.visibility === "internal" ? null : result;
        setQuestion({ warning, force, changed, checking });
      }
      if (warning instanceof Promise) {
        show(null, true);
        void warning.then((result) => show(result));
      } else {
        show(warning);
      }
    }),
    published: (warning) => {
      if (active.current === checkout) setNotice(warning);
    },
  }), [checkout]);
  function answer(allow: boolean) {
    pending.current?.(allow);
    pending.current = null;
    setQuestion(null);
  }
  return {
    review,
    feedback: (
      <>
        {question && <PushDialog {...question} answer={answer} />}
        {notice && <InternalPushNotice warning={notice} dismiss={() => setNotice(null)} />}
      </>
    ),
  };
}
