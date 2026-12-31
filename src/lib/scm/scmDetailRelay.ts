// A row clicked in the sidebar's source control: the source control window
// shows its detail. The window is another WebView, so the request goes through
// localStorage: a window that is open hears the storage event, a window that
// is being created reads it when it is ready, and whichever shows it takes it
// out of storage. It carries the repository's coordinates (path, kind, host),
// from which the window rebuilds the project.
import type { Project } from "@/types";
import { clientStorage } from "@/lib/persistence/clientStorage";
import type { RepositoryLocation } from "@/lib/scm/repositoryLocation";
import { openSourceControlWindow } from "@/lib/workspace/window/windows";

export interface ScmDetailRequest {
  kind: "file" | "commit";
  /** file이면 경로, commit이면 해시 */
  ref: string;
  /** gitExec용 저장소 좌표 — 창 쪽에서 합성 Project로 복원한다.
   *  (사이드바의 focus 프로젝트는 합성 id라 id 전달은 의미가 없다.) */
  project: RepositoryLocation & { name: string };
  /** When it was clicked (ms), which tells a window being created whether the
   *  click is its own (`OPENING_MS`). */
  at: number;
}

const KEY = "agent-ide-scm-detail";
/** How long after a click the page of the window it opens may begin to load.
 *  An opening is given 10 s (`SECONDARY_WINDOW_OPEN_TIMEOUT_MS`) and a window
 *  given up on can still come after that; this is three times the 10 s. A
 *  window that comes later starts without the click: the click's own window,
 *  or one opened by other means after a click that no window took. */
const OPENING_MS = 30_000;

function publishScmDetail(request: Omit<ScmDetailRequest, "at">) {
  try {
    clientStorage.setItem(KEY, JSON.stringify({ ...request, at: Date.now() }));
  } catch {
    // storage 불가 환경(테스트 등)에서는 조용히 무시 — 창은 수동 탐색 가능
  }
}

function parse(raw: string | null): ScmDetailRequest | null {
  if (!raw) return null;
  try {
    const v = JSON.parse(raw) as Partial<ScmDetailRequest>;
    if (
      (v.kind === "file" || v.kind === "commit") &&
      typeof v.ref === "string" &&
      typeof v.project?.path === "string" &&
      typeof v.project?.name === "string" &&
      (v.project?.kind === "local" || v.project?.kind === "ssh") &&
      typeof v.at === "number"
    ) {
      return v as ScmDetailRequest;
    }
  } catch {
    // 손상 값은 무시
  }
  return null;
}

/** Once, when the window is ready: the request of the click that opened this
 *  window, or of one made while it was loading. The click is measured against
 *  the moment this window's page began to load, so the time the page then
 *  takes does not count, and a slow window still starts with what was clicked.
 *  The request is taken out of storage, so a window opened afterwards starts
 *  without it, and so does this one when its page loads again. */
export function consumeFreshScmDetail(): ScmDetailRequest | null {
  const request = parse(clientStorage.getItem(KEY));
  clientStorage.removeItem(KEY);
  if (!request || performance.timeOrigin - request.at > OPENING_MS) return null;
  return request;
}

/** What a window that is open hears of a click. Gives the function that stops
 *  it. The request is taken out of storage here too; a newer click that is
 *  already there stays for its own notice. */
export function onScmDetail(callback: (request: ScmDetailRequest) => void): () => void {
  const listener = (event: StorageEvent) => {
    if (event.key !== KEY) return;
    const request = parse(event.newValue);
    if (!request) return;
    if (clientStorage.getItem(KEY) === event.newValue) clientStorage.removeItem(KEY);
    callback(request);
  };
  window.addEventListener("storage", listener);
  return () => window.removeEventListener("storage", listener);
}

/** 사이드바에서 행 클릭 → 소스 제어 창을 열고(이미 있으면 포커스) 상세 요청 발행. */
export function openScmDetailInWindow(
  kind: "file" | "commit",
  project: Project,
  ref: string,
) {
  void openSourceControlWindow();
  publishScmDetail({
    kind,
    ref,
    project: {
      path: project.path,
      name: project.name,
      kind: project.kind,
      sshHostId: project.sshHostId,
    },
  });
}
