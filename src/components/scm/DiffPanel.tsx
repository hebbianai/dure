import { type ReactNode, Suspense, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { DureLoader } from "@/components/ui/dure-loader";
import { Titled } from "@/components/ui/tooltip";
import { BreakableCode } from "@/components/ui/breakable-code";
import type { IDockviewPanelProps } from "dockview-react";
import {
  Columns2,
  FileDiff,
  GitCommitHorizontal,
  PanelLeftClose,
  PanelLeftOpen,
  RefreshCw,
  Rows2,
  Send,
  X,} from "lucide-react";
import { vcsStatusTone } from "@/lib/scm/status/vcsStatusTone";
import type { AgentDiffStat, ReviewSnapshotV1 } from "@/lib/ipc";
import { ResizablePanel } from "@/components/ui/resizable-panel";
import { recentFileLabel } from "@/lib/files/recentFilePathLabel";
import { DEFAULT_UI_PREFS } from "@/lib/settings/uiPrefs";
import { panelWidthCeiling } from "@/lib/workspace/panelResize";
import { statLabel, statTotals } from "@/lib/scm/diff/diffReview";
import type { GitReadFailureView } from "@/lib/scm/diff/gitReadFailure";
import { splitDiffSections } from "@/lib/scm/diff/diffSections";
import { diffLineHighlight } from "@/lib/scm/diff/diffReviewExtensions";
import { formatDiffComments, unsentComments } from "@/lib/scm/review/diffComments";
import { deliverAgentPrompt } from "@/lib/agents/agentDelivery";
import { workspacePerformance } from "@/lib/workspace/performance/workspacePerformance";
import { type DiffReviewPanelParams, newDiffReviewId, resolveDiffReviewTarget } from "@/lib/scm/review/diffReviewTarget";
import { diffReviewFailureView, readDiffReview } from "@/lib/scm/review/diffReviewReader";
import { t } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { LazyCodeEditor } from "@/components/editor/LazyCodeEditor";
import { SplitDiffView } from "@/components/scm/SplitDiffView";
import { usePaneFirstReveal } from "@/components/workspace/usePaneFirstReveal";
import { LoadingStatus, PanelStatus } from "@/components/common/PanelStatus";
import { GitFailureScreen } from "@/components/scm/GitFailureNote";
import { IconButton } from "@/components/ui/icon-button";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import {
  persistDiffFileListWidth,
  useDiffPanelState,
  useDiffReviewCommentsState,
} from "@/components/scm/useDiffPanelState";

/**
 * 읽기 전용 Diff Review pane — worktree가 fork-point(기본 브랜치와의
 * merge-base) 대비 무엇을 바꿨는지 보여준다. 커밋 + 미커밋 + untracked 전부.
 * SSH 프로젝트의 worktree는 git이 그 Host에서 돌고 화면은 여기 남는다.
 * managed agent는 코멘트→프롬프트 회신도 제공하고 standalone은 읽기 전용이다.
 */
export function DiffPanel(props: IDockviewPanelProps<DiffReviewPanelParams>) {
  const revealed = usePaneFirstReveal(props.api);
  const [id] = useState(newDiffReviewId);
  const { params, api } = props;
  useEffect(() => {
    if (!params.reviewId && typeof api.updateParameters === "function") {
      api.updateParameters({ ...params, reviewId: id });
    }
  }, [api, params, id]);
  return <DiffReview params={params} reviewId={params.reviewId ?? id} paneId={api.id} revealed={revealed} />;
}

function ReviewFilePath({ path }: { path: string }) {
  const { name, directory } = recentFileLabel(path);
  return (
    <span className="min-w-0 flex-1">
      <span className="block wrap-anywhere whitespace-pre-wrap">
        <BreakableCode>{name}</BreakableCode>
      </span>
      {directory && <span className="block truncate text-meta text-muted-foreground">{directory}</span>}
    </span>
  );
}

/** A review can also open beside a conversation or in its own window.
 * Only a dock pane persists its review id in a layout. */
export function DiffReview(props: {
  params: DiffReviewPanelParams;
  reviewId: string;
  paneId: string;
  revealed?: boolean;
  onStat?: (stat: AgentDiffStat | undefined) => void;
  lineAction?: (file: string, patch: string, line: number) => ReactNode;
}) {
  const { reviewId, paneId, revealed = true, onStat, lineAction } = props;
  const parameterReviewId = props.params.reviewId;
  const legacyAgentId = props.params.agentId;
  const standaloneCwd = props.params.cwd;
  const {
    legacyAgent,
    sshHostId,
    setUiPrefs,
    storedListWidth,
    diffWordWrap,
    defaultDiffFileTree,
    defaultDiffView,
    markdownReviewNotes,
  } = useDiffPanelState(legacyAgentId, props.params.hostId);
  const target = useMemo(
    () => resolveDiffReviewTarget({ agentId: legacyAgentId, cwd: standaloneCwd }, legacyAgent),
    [legacyAgentId, standaloneCwd, legacyAgent],
  );
  const [snapshot, setSnapshot] = useState<ReviewSnapshotV1 | null>(null);
  // 읽지 못한 비교는 마지막으로 읽은 비교가 대신 답하지 않는다 — 다음 읽기가
  // 성공할 때까지 숫자·목록·본문을 내리고, 그 자리에 왜 못 읽었는지를 둔다.
  const [readFailure, setReadFailure] = useState<GitReadFailureView | null>(null);
  const reviewTarget = snapshot?.target;
  const stat = readFailure === null ? snapshot?.review : undefined;
  const diffText = stat?.diff ?? "";
  const resolvedWorktreePath = stat?.worktreePath ?? "";
  const [selected, setSelected] = useState<string | null>(null);
  // Work's narrow line review has its own local controls. Only wide diffs
  // remember the layout and tree for the next opening.
  const [showFileList, setShowFileList] = useState(!!lineAction || defaultDiffFileTree === "shown");
  const [diffView, setDiffView] = useState(lineAction ? "inline" as const : defaultDiffView);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [draft, setDraft] = useState("");
  const [sending, setSending] = useState(false);
  // 에디터 커서 라인 — 라인 앵커 코멘트(L{n}에 추가)의 앵커.
  const [cursorLine, setCursorLine] = useState(1);
  const feedbackAgentId =
    reviewTarget?.feedbackAgentId ??
    (!parameterReviewId && target.status === "ready" ? target.feedbackAgentId : undefined);
  const {
    agent,
    comments,
    addDiffComment,
    removeDiffComment,
    markDiffCommentsSent,
  } = useDiffReviewCommentsState(feedbackAgentId);

  const sourcePath = target.status === "ready" ? target.sourcePath : undefined;
  const sourceSessionId = props.params.sessionId ?? legacyAgent?.sessionId;
  // 연속 새로고침의 순서 보장 — 늦게 도착한 이전 스냅샷이 최신을 덮지 않게.
  const refreshSeqRef = useRef(0);

  // pane-open 지연 계측: 마운트 → 에디터(lazy CodeMirror) 준비까지.
  useEffect(() => {
    workspacePerformance.beginPaneOpen(paneId, "diff");
  }, [paneId]);
  const handleEditorReady = useCallback(() => {
    workspacePerformance.markPaneReady(paneId);
  }, [paneId]);

  // 나란히 보기는 lazy CodeMirror를 쓰지 않으므로 계측 완료 신호를 직접 낸다.
  // 반드시 beginPaneOpen effect보다 뒤에 선언해야 한다 — effect는 선언 순서대로
  // 돌기 때문에, 앞에 두면 샘플이 생기기 전에 불려 in-flight로 남는다.
  useEffect(() => {
    if (diffView === "split") workspacePerformance.markPaneReady(paneId);
  }, [diffView, paneId]);

  const refresh = useCallback(async () => {
    const seq = ++refreshSeqRef.current;
    setBusy(true);
    setError(null);
    try {
      const snapshot = await readDiffReview(sshHostId, {
        reviewId,
        path: sourcePath ?? "",
        sourceSessionId,
        feedbackAgentId: target.status === "ready" ? target.feedbackAgentId : undefined,
      });
      if (seq !== refreshSeqRef.current) return;
      const rv = snapshot.review;
      setSnapshot(snapshot);
      setReadFailure(null);
      // 사라진 파일을 가리키는 stale 선택은 전체 보기로 되돌린다.
      setSelected((prev) => (prev && rv.files.some((f) => f.path === prev) ? prev : null));
    } catch (e) {
      if (seq === refreshSeqRef.current) setReadFailure(diffReviewFailureView(e));
    } finally {
      if (seq === refreshSeqRef.current) setBusy(false);
    }
  }, [sshHostId, reviewId, sourcePath, sourceSessionId, target]);

  // 명시적인 재-open은 새 reviewId를 부여한다. 이전 비동기 응답도 무효화해
  // 다른 review의 스냅샷이 잠깐 보이지 않게 한다.
  useEffect(() => {
    refreshSeqRef.current += 1;
    setSnapshot(null);
    setReadFailure(null);
    setSelected(null);
    setError(null);
  }, [reviewId]);

  // 숨은 탭·오프스크린 데스크탑에서 마운트만으로 diff(index 사본 + merge-base
  // + full diff)를 만들지 않는다 — 첫 조회는 실제로 보일 때(P0-c).
  useEffect(() => {
    if (revealed) refresh();
  }, [revealed, refresh]);

  useEffect(() => {
    onStat?.(stat);
  }, [onStat, stat]);

  const sections = useMemo(
    () => new Map(splitDiffSections(diffText).filter((s) => s.file !== null).map((s) => [s.file, s.text])),
    [diffText],
  );
  const totals = useMemo(() => statTotals(stat?.files ?? []), [stat]);

  const list = comments ?? [];
  const pending = useMemo(() => unsentComments(list), [list]);

  const addComment = useCallback(() => {
    const body = draft.trim();
    if (!body || selected === null || !feedbackAgentId) return;
    addDiffComment({
      agentId: feedbackAgentId,
      filePath: selected,
      line: 0,
      body,
      now: Date.now(),
    });
    setDraft("");
  }, [draft, selected, feedbackAgentId, addDiffComment]);

  const sendComments = useCallback(async () => {
    if (!agent || pending.length === 0 || sending) return;
    const snapshot = pending.map((c) => ({ id: c.id, body: c.body }));
    const text = formatDiffComments(pending);
    setSending(true);
    setError(null);
    try {
      await deliverAgentPrompt(agent, text);
      // 전달된 시점의 본문과 아직 일치하는 코멘트만 sent 처리(전송 중 수정 대비).
      if (feedbackAgentId) markDiffCommentsSent(feedbackAgentId, snapshot, Date.now());
    } catch (e) {
      setError(String(e));
    } finally {
      setSending(false);
    }
  }, [agent, pending, sending, feedbackAgentId, markDiffCommentsSent]);

  if (!parameterReviewId && !reviewTarget && target.status === "missing-agent")
    return <div className="p-3 text-xs text-muted-foreground">{t("common.agentNotFound")}</div>;
  if (!parameterReviewId && !reviewTarget && target.status === "missing-path")
    return <div className="p-3 text-xs text-muted-foreground">{t("panels.diff.noWorkingDirectory")}</div>;

  const revisionLabel =
    reviewTarget?.headCommitSha.slice(0, 8) ?? (target.status === "ready" ? target.revisionLabel : "HEAD");
  const shownWorktreePath = reviewTarget?.worktreePath ?? sourcePath ?? "";
  const shownDiff = selected === null ? diffText : (sections.get(selected) ?? t("panels.diff.emptyFileDiff"));
  // diffDocument 모드가 파일 경계별 언어를 스스로 고른다 — 선택 파일은 경계
  // 없는 조각일 수 있어 fallback 언어 판별용으로 경로를 넘긴다.
  const syntaxFileName = selected ?? "review.diff";

  // 라인 앵커 코멘트 — 커서가 가리키는 diff 라인 번호와 그 내용을 스냅샷으로
  // 함께 저장한다 (코드가 움직여도 프롬프트는 리뷰 시점 인용을 유지).
  const addLineComment = () => {
    const body = draft.trim();
    if (!body || selected === null || !feedbackAgentId) return;
    const lineText = shownDiff.split("\n")[cursorLine - 1] ?? "";
    addDiffComment({
      agentId: feedbackAgentId,
      filePath: selected,
      line: cursorLine,
      lineText,
      body,
      now: Date.now(),
    });
    setDraft("");
  };

  return (
    <div className="@container/review flex h-full min-h-0 min-w-0 flex-1 flex-col bg-glass-pane">
      {/* A refused read leaves nothing for this line to name or toggle, and
          the refusal carries its own Refresh: the line returns with the next
          read that succeeds. */}
      {readFailure === null && (
        <div className="grid shrink-0 grid-cols-[auto_minmax(0,1fr)_repeat(3,auto)] items-center gap-x-2 border-b px-2 py-1 @2xl/review:flex @2xl/review:h-7 @2xl/review:py-0">
          <GitCommitHorizontal className="size-3.5 shrink-0 text-muted-foreground" />
          <span className="font-mono text-xs wrap-anywhere text-muted-foreground @max-2xl/review:line-clamp-2 @2xl/review:truncate">
            {stat ? `${stat.baseRef} @ ${stat.mergeBase.slice(0, 8)} → ${revisionLabel}` : "…"}
          </span>
          <Titled title={resolvedWorktreePath || shownWorktreePath}>
            <span
              className="col-start-2 row-start-2 min-w-0 font-mono text-meta wrap-anywhere text-muted-foreground @max-2xl/review:line-clamp-2 @2xl/review:truncate @2xl/review:text-[10px] @2xl/review:text-muted-foreground/70"
              aria-label={resolvedWorktreePath || shownWorktreePath}
            >
              {resolvedWorktreePath}
            </span>
          </Titled>
          {stat && (
            <span className="col-span-3 col-start-3 row-start-2 ml-1 shrink-0 justify-self-end font-mono text-xs">
              <span className="text-vcs-added">+{totals.added}</span>{" "}
              <span className="text-vcs-deleted">−{totals.deleted}</span>
              {totals.binary > 0 && (
                <span className="text-muted-foreground"> · {totals.binary} BIN</span>
              )}
            </span>
          )}
          <IconButton
            className="ml-auto size-5 rounded hover:bg-accent"
            onClick={() => {
              const next = diffView === "inline" ? "split" : "inline";
              setDiffView(next);
              if (!lineAction) setUiPrefs({ defaultDiffView: next });
            }}
            title={diffView === "inline" ? t("panels.diff.sideBySideView") : t("panels.diff.inlineView")}
            pressed={diffView === "split"}
          >
            {diffView === "inline" ? <Columns2 className="size-3.5" /> : <Rows2 className="size-3.5" />}
          </IconButton>
          <IconButton
            className="size-5 rounded hover:bg-accent"
            onClick={() => {
              setShowFileList(!showFileList);
              if (!lineAction) setUiPrefs({ defaultDiffFileTree: showFileList ? "hidden" : "shown" });
            }}
            title={showFileList ? t("panels.diff.fileList.hide") : t("panels.diff.fileList.show")}
            pressed={showFileList}
          >
            {showFileList ? <PanelLeftClose className="size-3.5" /> : <PanelLeftOpen className="size-3.5" />}
          </IconButton>
          <IconButton
            className="size-5 rounded hover:bg-accent"
            onClick={refresh}
            title={t("common.refresh")}
            showTooltip={false}
          >
            {busy ? <DureLoader decorative /> : <RefreshCw className="size-3.5" />}
          </IconButton>
        </div>
      )}

      {error && (
        <pre className="shrink-0 overflow-auto border-b px-3 py-2 font-mono text-[11px] whitespace-pre-wrap text-destructive">
          {error}
        </pre>
      )}

      {stat === undefined ? (
        readFailure === null ? (
          <LoadingStatus className="min-h-0 flex-1" />
        ) : (
          <GitFailureScreen failure={readFailure} hostId={sshHostId} onRefresh={refresh} busy={busy} />
        )
      ) : (
      <div className="flex min-h-0 flex-1 @max-2xl/review:flex-col">
        {showFileList && (
        <ResizablePanel
          side="left"
          label={t("panels.diff.fileList.resize")}
          preferred={storedListWidth}
          layout={(room) => {
            const max = lineAction ? Math.floor(room * 0.4) : panelWidthCeiling(room);
            return { min: Math.min(160, max), max, initial: DEFAULT_UI_PREFS.diffFileListWidth };
          }}
          onWidth={(width) => persistDiffFileListWidth(width ?? DEFAULT_UI_PREFS.diffFileListWidth)}
          className={cn(
            "@max-2xl/review:max-h-2/5 @max-2xl/review:border-b @max-2xl/review:min-w-full @max-2xl/review:max-w-full",
            "@max-2xl/review:[&>[role=separator]]:hidden @2xl/review:min-w-[160px] @2xl/review:border-r",
            lineAction ? "@2xl/review:max-w-2/5" : "@2xl/review:max-w-1/2",
          )}
        >
        <div className="h-full overflow-auto py-1">
          <button type="button"
            className={cn(
              "flex w-full items-center gap-2 px-2 py-1 text-left font-mono text-xs hover:bg-accent",
              selected === null && "bg-accent",
            )}
            onClick={() => setSelected(null)}
          >
            <FileDiff className="size-3.5 shrink-0 text-muted-foreground" />
            <span className="truncate">
              {t("panels.diff.allFiles", { n: stat?.files.length ?? 0 })}
            </span>
          </button>
          {stat?.files.length === 0 && (
            <div className="px-2 py-1 text-xs text-muted-foreground">
              {t("panels.diff.noChangesVsBase")}
            </div>
          )}
          {stat?.files.map((f) => (
            <Titled key={f.path} title={f.oldPath ? `${f.oldPath} → ${f.path}` : f.path}>
              <button
                type="button"
                className={cn(
                  "flex w-full items-start gap-2 px-2 py-1 text-left font-mono text-xs hover:bg-accent",
                  selected === f.path && "bg-accent",
                )}
                onClick={() => { setSelected(f.path); setCursorLine(1); }}
                aria-label={f.path}
              >
                <span className={cn("w-3 shrink-0", vcsStatusTone(f.status))}>{f.status}</span>
                <ReviewFilePath path={f.path} />
                <span className="shrink-0 text-muted-foreground">{statLabel(f)}</span>
              </button>
            </Titled>
          ))}
        </div>
        </ResizablePanel>
        )}

        <div className="min-h-0 min-w-0 flex-1">
          {diffView === "split" ? (
            <SplitDiffView diffText={shownDiff} />
          ) : (
            <Suspense
              fallback={
                <PanelStatus size="xs">{t("common.editorLoading")}</PanelStatus>
              }
            >
              <LazyCodeEditor
                value={shownDiff}
                fileName={syntaxFileName}
                diffDocument
                readOnly
                wordWrap={diffWordWrap}
                extraExtensions={diffLineHighlight}
                onCursor={(line) => setCursorLine(line)}
                onReady={handleEditorReady}
              />
            </Suspense>
          )}
        </div>
      </div>
      )}

      {/* 리뷰 코멘트 루프는 수신 agent binding이 있을 때만 제공한다. standalone
          worktree diff는 안전한 1차 범위에서 읽기 전용이다. */}
      {stat && !busy && selected && diffView === "inline" && sections.has(selected) &&
        lineAction?.(selected, shownDiff, cursorLine)}
      {!lineAction && feedbackAgentId && agent && markdownReviewNotes && (
        <div className="shrink-0 border-t">
          {list.length > 0 && (
            <ul className="max-h-28 overflow-auto px-2 py-1">
              {list.map((c) => (
                <li key={c.id} className="flex items-start gap-1.5 py-0.5 text-[11px]">
                  <Titled title={c.sentAt ? t("panels.diff.comments.delivered") : t("panels.diff.comments.undelivered")}>
                    <span
                      className={cn(
                        "mt-0.5 size-1.5 shrink-0 rounded-full",
                        c.sentAt ? "bg-muted-foreground/40" : "bg-status-warn",
                      )}
                    />
                  </Titled>
                  <Titled title={c.filePath}>
                    <button type="button"
                      className="min-w-0 shrink-0 truncate font-mono text-muted-foreground underline decoration-muted-foreground/40 decoration-dotted underline-offset-2 hover:text-foreground"
                      style={{ maxWidth: "9rem" }}
                      onClick={() => setSelected(c.filePath)}
                    >
                      {c.filePath.split("/").pop()}
                      {c.line > 0 ? `:L${c.line}` : ""}
                    </button>
                  </Titled>
                  <span className="min-w-0 flex-1 truncate">{c.body}</span>
                  <IconButton
                    className="size-5 shrink-0 hover:text-destructive"
                    onClick={() => removeDiffComment(feedbackAgentId, c.id)}
                    title={t("panels.diff.comments.delete")}
                  >
                    <X className="size-3" />
                  </IconButton>
                </li>
              ))}
            </ul>
          )}
          <div className="flex items-end gap-1.5 p-1.5">
            <Textarea
              className="min-h-8 flex-1 resize-none text-xs"
              rows={1}
              value={draft}
              onChange={(e) => setDraft(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
                  e.preventDefault();
                  addComment();
                }
              }}
              placeholder={
                selected === null
                  ? t("panels.diff.comments.selectFilePrompt")
                  : t("panels.diff.comments.placeholder", {
                      f: selected.split("/").pop() ?? "",
                    })
              }
              disabled={selected === null}
            />
            <Button type="button" size="xs" variant="outline"
              className="shrink-0"
              onClick={addComment}
              disabled={selected === null || draft.trim() === ""}
            >
              {t("common.add")}
            </Button>
            <Button type="button" size="xs" variant="outline"
              className="shrink-0"
              onClick={addLineComment}
              disabled={selected === null || draft.trim() === ""}
              title={t("panels.diff.comments.anchorHint")}
            >
              {t("panels.diff.comments.addAtLine", { n: cursorLine })}
            </Button>
            <Button type="button" size="xs"
              className="shrink-0"
              onClick={sendComments}
              disabled={pending.length === 0 || sending}
              title={t("panels.diff.comments.sendUndeliveredHint")}
            >
              {sending ? <DureLoader decorative /> : <Send />}
              {t("panels.diff.comments.send", { n: pending.length })}
            </Button>
          </div>
        </div>
      )}
    </div>
  );
}
