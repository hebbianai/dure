import type { GitActionFailure } from "@/lib/scm/desktopGit";
import { cn } from "@/lib/utils";

/** A failed source-control action: the sentence first, then git's own words
 *  as a smaller, muted line under it (one line per git command that failed).
 *  Long tokens such as remote paths wrap; words stay whole. */
export function GitFailureNote({
  failure,
  className,
}: {
  failure: GitActionFailure;
  className?: string;
}) {
  return (
    <div role="alert" className={cn("break-words", className)}>
      <p className="text-meta text-destructive">{failure.message}</p>
      <p className="mt-0.5 font-mono text-[10px] leading-[14px] whitespace-pre-line text-muted-foreground">
        {failure.detail}
      </p>
    </div>
  );
}
