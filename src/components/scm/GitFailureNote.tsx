import { PanelStatus } from "@/components/common/PanelStatus";
import { SshFailure } from "@/components/ssh/SshRefusalNotice";
import { Button } from "@/components/ui/button";
import type { GitActionFailure } from "@/lib/scm/desktopGit";
import { t } from "@/lib/i18n";
import { cn } from "@/lib/utils";

/** A failed source-control action: the sentence first, then git's own words
 *  as a smaller, muted line under it (one line per git command that failed).
 *  Long tokens such as remote paths wrap; words stay whole. */
export function GitFailureNote({
  failure,
  hostId,
  className,
}: {
  failure: GitActionFailure;
  hostId?: string | null;
  className?: string;
}) {
  return (
    <SshFailure error={failure.detail} hostId={hostId} className={className}>
      <div role="alert" className={cn("break-words", className)}>
        <p className="text-meta text-destructive">{failure.message}</p>
        <p className="mt-0.5 font-mono text-[10px] leading-[14px] whitespace-pre-line text-muted-foreground">
          {failure.detail}
        </p>
      </div>
    </SshFailure>
  );
}

/** A pane with nothing to show because git could not read its repository:
 *  the sentence centred, git's own words muted under it when there are any,
 *  and Refresh to read again. Every Git pane that cannot read its checkout
 *  shows this, so those failures look alike. A Host that refused its key
 *  shows the refusal notice with its command instead. */
export function GitFailureScreen({
  failure,
  hostId,
  onRefresh,
  busy = false,
}: {
  failure: { message: string; detail: string | null };
  hostId?: string | null;
  onRefresh: () => void;
  busy?: boolean;
}) {
  return (
    <PanelStatus size="xs" className="min-h-0 flex-1 px-6 text-center">
      {/* The notice is an alert of its own, so the alert is the column inside. */}
      <SshFailure error={failure.detail} hostId={hostId} onRetry={onRefresh} busy={busy}>
        <div role="alert" className="flex flex-col items-center gap-2">
          <p className="max-w-sm">{failure.message}</p>
          {failure.detail && (
            <p className="max-w-md font-mono text-[11px] break-words whitespace-pre-wrap text-muted-foreground/70">
              {failure.detail}
            </p>
          )}
          <Button type="button" size="xs" variant="outline" onClick={onRefresh} disabled={busy}>
            {t("common.refresh")}
          </Button>
        </div>
      </SshFailure>
    </PanelStatus>
  );
}
