import type { FileTarget } from "@/lib/files/fileTarget";
import { pathBasename } from "@/lib/files/paths";
import { lazy, Suspense, useCallback, useEffect, useMemo, useState } from "react";
import type { IDockviewPanelProps } from "dockview-react";
import { applyAutomaticPaneTitle } from "@/lib/workspace/pane/paneTitleOverrideStore";
import Markdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import rehypeHighlight from "rehype-highlight";
import "highlight.js/styles/github-dark.css";
import { Eye, FileWarning, Pencil, Save, Undo2 } from "lucide-react";
import type { FileContent } from "@/lib/ipc/files";
import { t } from "@/lib/i18n";
import { documentIsDirty, isTextFile, canEditFile } from "@/lib/files/fileDocument";
import { useFileDocument } from "@/components/files/useFileDocument";
import { languageLabel } from "@/lib/editor/codeLang";
import { workspacePerformance } from "@/lib/workspace/performance/workspacePerformance";
import { LazyCodeEditor } from "@/components/editor/LazyCodeEditor";
import { HtmlFileBody } from "@/components/files/HtmlFileBody";
import { ImageViewerBody } from "@/components/files/ImageViewerBody";
import { MarkdownFileImage } from "@/components/files/MarkdownFileImage";
import { MarkdownFileCodeBlock } from "@/components/files/MarkdownFileCodeBlock";
import { OpenExternallyButton } from "@/components/files/OpenExternallyButton";
import { PdfFileBody } from "@/components/files/PdfFileBody";
import { hasRenderedView, isHtmlFileName } from "@/lib/files/htmlPreview";
import { fileMediaSource } from "@/lib/files/presentedMedia";
import { useFileViewerPanelState } from "@/components/files/useFileViewerPanelState";
import { completeFileReveal, useFileReveal } from "@/lib/files/fileReveal";
import { PanelStatus } from "@/components/common/PanelStatus";
import { SshFailure } from "@/components/ssh/SshRefusalNotice";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/icon-button";
import { RefreshButton } from "@/components/ui/refresh-button";
export type FileViewerParams = FileTarget;

/** Rare, and its marks bring the editor's code with them. */
const FileVersionChoice = lazy(() =>
  import("@/components/files/FileVersionChoice").then((module) => ({ default: module.FileVersionChoice })),
);

function fmtSize(n: number): string {
  if (n >= 1 << 20) return `${(n / (1 << 20)).toFixed(1)} MB`;
  if (n >= 1 << 10) return `${(n / (1 << 10)).toFixed(1)} KB`;
  return `${n} B`;
}

export function FileViewerPanel(
  props: IDockviewPanelProps<FileViewerParams> & {
    /** Shown only: no editor input, no source toggle, no save. */
    readOnly?: boolean;
  },
) {
  const { source } = props.params;
  const readOnly = props.readOnly === true;
  const { autoSaveDelayMs, autoSaveEnabled, minimap } = useFileViewerPanelState();
  const { path: activePath, file, error, candidates, loading, saving, draft, restoredDraft, diskChanged, document } = useFileDocument(props.params, autoSaveEnabled && !readOnly, autoSaveDelayMs, readOnly);
  const dirty = documentIsDirty({ file, draft });
  // Markdown and HTML open rendered; this toggles them to their source.
  const [sourceMode, setSourceMode] = useState(false);
  const [cursor, setCursor] = useState<{ line: number; col: number }>({ line: 1, col: 1 });
  const renderedView = file !== null && hasRenderedView(file);
  // Whole text the editor can hold; a read-only file shows it there unedited.
  const textual = canEditFile(file);
  const editable = textual && !readOnly;
  const reveal = useFileReveal(props.params);
  useEffect(() => setSourceMode(false), [document]);
  useEffect(() => {
    if (restoredDraft && renderedView) setSourceMode(true);
  }, [restoredDraft, renderedView]);
  // A line names source text, so Markdown and HTML show their source for it.
  useEffect(() => {
    if (reveal && renderedView && editable) setSourceMode(true);
  }, [reveal, renderedView, editable]);
  // pane-open 지연 계측: 마운트 → 파일 로드 + 에디터(lazy CodeMirror) 준비까지.
  const paneId = props.api.id;
  useEffect(() => {
    workspacePerformance.beginPaneOpen(paneId, "file");
  }, [paneId]);
  const handleEditorReady = useCallback(() => {
    workspacePerformance.markPaneReady(paneId);
  }, [paneId]);
  useEffect(() => {
    if (file) applyAutomaticPaneTitle(props.api, dirty ? `● ${file.name}` : file.name);
  }, [file, dirty, props.api]);

  const showEditor = textual && (!renderedView || (editable && sourceMode));
  const body = draft ?? file?.content ?? "";
  const kindLabel = file && (showEditor || isHtmlFileName(file.name)) ? languageLabel(file.name) : file?.kind;

  return (
    <div className="flex h-full flex-col text-foreground">
      <div className="flex h-7 shrink-0 items-center gap-2 border-b border-border/60 px-2">
        {file && (
          <span className="text-[10px] text-muted-foreground">
            {kindLabel} · {fmtSize(file.size)}
            {file.truncated && ` · ${t("panels.fileViewer.truncated")}`}
          </span>
        )}
        {source === "ssh" && (
          <span className="rounded bg-muted px-1 text-[9px] text-muted-foreground">{t("common.remote")}</span>
        )}
        {file?.truncated && isTextFile(file) && (
          <span className="rounded bg-status-warn/12 px-1 text-[9px] text-foreground">
            {t("panels.fileViewer.tooLargeToEdit")}
          </span>
        )}
        {showEditor && !diskChanged && (
          <span className="text-[10px] text-muted-foreground/70">
            {t("{line}:{col}", { line: cursor.line, col: cursor.col })}
          </span>
        )}

        <div className="ml-auto flex items-center gap-0.5">
          {dirty && !diskChanged && (
            <>
              <Button
                type="button"
                variant="ghost"
                size="xs"
                title={t("panels.fileViewer.revert")}
                onClick={document.revert}
              >
                <Undo2 />
                {t("panels.fileViewer.revert")}
              </Button>
              <Button
                type="button"
                size="xs"
                title={t("panels.fileViewer.save")}
                onClick={() => void document.save()}
                disabled={saving}
              >
                <Save />
                {saving ? t("common.saving") : t("common.save")}
              </Button>
            </>
          )}
          {renderedView && editable && (
            <IconButton
              title={sourceMode ? t("common.preview") : t("panels.fileViewer.editSource")}
              onClick={() => setSourceMode((v) => !v)}
            >
              {sourceMode ? <Eye /> : <Pencil />}
            </IconButton>
          )}
          <RefreshButton
            title={dirty && !diskChanged ? t("panels.fileViewer.reloadDiscardEdits") : t("common.refresh")}
            aria-label={t("common.refresh")}
            busy={loading}
            onClick={() => void document.load(activePath, !diskChanged)}
          />
        </div>
      </div>

      <div className="min-h-0 flex-1 overflow-hidden">
        {candidates.length > 0 ? (
          <CandidatePicker
            missingPath={activePath}
            candidates={candidates}
            onPick={(picked) => void document.load(picked)}
          />
        ) : error ? (
          <PanelStatus>
            <FileWarning className="size-6" />
            <SshFailure
              error={error}
              hostId={props.params.source === "ssh" ? props.params.hostId : undefined}
              onRetry={() => void document.load(activePath)}
              className="px-4"
            >
              {/* 원문 오류("No such file... (os error 2)")를 그대로 던지지 않는다 —
                  터미널에 찍힌 경로를 클릭했을 때 가장 흔한 원인은 그 사이 파일이
                  지워진 것이다(QA 산출물은 검증 직후 정리하는 규칙). 사람이 다음
                  행동을 고를 수 있는 문장을 먼저 두고, 원문은 근거로 남긴다. */}
              {/No such file|os error 2/i.test(error) ? (
                <p className="max-w-md px-4 text-center">
                  {t("panels.fileViewer.fileGone")}
                </p>
              ) : null}
              <p
                className="max-w-md break-all px-4 text-center text-xs opacity-70"
                data-selectable
              >
                {error}
              </p>
            </SshFailure>
          </PanelStatus>
        ) : loading || !file ? (
          <div className="p-4 text-sm text-muted-foreground">{t("common.loading")}</div>
        ) : diskChanged ? (
          <Suspense
            fallback={<div className="p-4 text-sm text-muted-foreground">{t("common.loading")}</div>}
          >
            <FileVersionChoice
              fileName={file.name}
              disk={file.content}
              edit={draft ?? ""}
              onUseDisk={document.revert}
              onKeepEdit={document.keepEdit}
            />
          </Suspense>
        ) : showEditor ? (
          <Suspense
            fallback={<div className="p-4 text-sm text-muted-foreground">{t("common.loading")}</div>}
          >
            <LazyCodeEditor
              value={body}
              fileName={file.name}
              minimap={minimap}
              readOnly={readOnly}
              onChange={readOnly ? undefined : document.change}
              onSave={readOnly ? undefined : () => void document.save()}
              onCursor={(line, col) => setCursor({ line, col })}
              onReady={handleEditorReady}
              reveal={reveal}
              onRevealed={(id) => completeFileReveal(props.params, id)}
            />
          </Suspense>
        ) : (
          <div className="h-full overflow-auto">
            <FileBody paneId={paneId} file={file} text={body} target={props.params} />
          </div>
        )}
      </div>
    </div>
  );
}

/**
 * 이름만 일치하는 파일이 여러 개일 때 고르게 한다.
 * 후보는 백엔드가 "찾던 경로와 뒤에서부터 몇 구간이 겹치는지"로 정렬해 준다.
 */
function CandidatePicker({
  missingPath,
  candidates,
  onPick,
}: {
  missingPath: string;
  candidates: string[];
  onPick: (path: string) => void;
}) {
  const name = pathBasename(missingPath);
  return (
    <div className="h-full overflow-auto px-4 py-4">
      <p className="text-xs text-muted-foreground">
        {t("panels.fileViewer.pickCandidate", { name })}
      </p>
      <ul className="mt-3 flex flex-col gap-1">
        {candidates.map((c) => (
          <li key={c}>
            <button type="button"
              className="w-full rounded px-2 py-1.5 text-left font-mono text-xs break-all text-foreground/90 hover:bg-accent"
              onClick={() => onPick(c)}
            >
              {c}
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}

/** Rendered Markdown whose relative images load from beside the file. */
function MarkdownFileBody({ content, document }: { content: string; document: FileTarget }) {
  const { path, source, hostId, sessionId } = document;
  // Renderer functions are React component types; keep them stable so loaded images survive re-renders.
  const components = useMemo<Components>(
    () => ({
      pre: MarkdownFileCodeBlock,
      img: ({ src, alt, title }) => (
        <MarkdownFileImage
          document={{ path, source, hostId, sessionId }}
          src={typeof src === "string" ? src : undefined}
          alt={alt}
          title={title}
        />
      ),
    }),
    [path, source, hostId, sessionId],
  );
  return (
    <div className="prose-terminal mx-auto max-w-3xl px-6 py-5">
      <Markdown remarkPlugins={[remarkGfm]} rehypePlugins={[rehypeHighlight]} components={components}>
        {content}
      </Markdown>
    </div>
  );
}

function FileBody({
  file,
  text,
  target,
  paneId,
}: {
  file: FileContent;
  /** The document text shown rendered: the unsaved draft when there is one. */
  text: string;
  /** Where the pane reads the file from; `file.path` is the path actually read. */
  target: FileTarget;
  /** The pane showing the file, so its reports land there. */
  paneId?: string;
}) {
  const local = target.source === "local";
  const mediaSource = fileMediaSource(file);
  if (file.kind === "markdown") {
    return <MarkdownFileBody content={text} document={{ ...target, path: file.path }} />;
  }
  if (file.kind === "text" && !file.truncated && isHtmlFileName(file.name)) {
    return <HtmlFileBody content={text} document={{ ...target, path: file.path }} name={file.name} paneId={paneId} />;
  }
  if (file.kind === "image" && mediaSource) {
    return <ImageViewerBody src={mediaSource} name={file.name} />;
  }
  if (file.kind === "video" && mediaSource) {
    // muted는 초기 상태일 뿐 컨트롤로 해제할 수 있다 — 캡션 트랙이 없는 임의
    // 파일 뷰어에서 useMediaCaption 규칙과 양립하는 유일한 정직한 형태.
    return (
      <div className="flex h-full flex-col items-center justify-center gap-3 p-4">
        {file.truncated ? (
          <p className="text-xs text-muted-foreground">
            {t("panels.fileViewer.mediaPreviewCap")}
          </p>
        ) : null}
        <video
          controls
          muted
          src={mediaSource}
          className="min-h-0 max-w-full flex-1 object-contain"
        />
        {local ? <OpenExternallyButton path={file.path} paneId={paneId} /> : null}
      </div>
    );
  }
  if (file.kind === "pdf") {
    return (
      <div className="flex h-full flex-col">
        <PdfFileBody file={file} />
        {local ? (
          <div className="flex shrink-0 justify-center py-1">
            <OpenExternallyButton path={file.path} paneId={paneId} />
          </div>
        ) : null}
      </div>
    );
  }
  if (file.kind === "binary") {
    return (
      <PanelStatus>
        <FileWarning className="size-6" />
        <p>{t("panels.fileViewer.binaryNoPreview", { size: fmtSize(file.size) })}</p>
        {local ? <OpenExternallyButton path={file.path} paneId={paneId} /> : null}
      </PanelStatus>
    );
  }
  // text — 상한(25MB)을 넘겨 잘린 파일만 여기로 온다. 편집을 막고 읽기 전용으로
  // 보여준다 (일부만 저장하면 나머지가 날아간다).
  return (
    <pre className="overflow-auto px-4 py-3 font-mono text-xs leading-relaxed whitespace-pre">
      {file.content}
    </pre>
  );
}
