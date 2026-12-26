// 사이드바 SCM → 소스 제어 창으로 상세 요청 전달 (localStorage 브로드캐스트).
// 창은 별도 웹뷰라 직접 호출이 안 된다 — focusCtxBroadcast와 같은 storage
// 이벤트 문법. 저장소 좌표(path·kind·host)를 실어 보내 수신 쪽에서 복원한다.
import type { Project } from "@/types";
import type { RepositoryLocation } from "@/lib/scm/repositoryLocation";
import { openSourceControlWindow } from "@/lib/workspace/window/windows";

export interface ScmDetailRequest {
  kind: "file" | "commit";
  /** file이면 경로, commit이면 해시 */
  ref: string;
  /** gitExec용 저장소 좌표 — 창 쪽에서 합성 Project로 복원한다.
   *  (사이드바의 focus 프로젝트는 합성 id라 id 전달은 의미가 없다.) */
  project: RepositoryLocation & { name: string };
  /** When it was clicked (ms): a request no window took is dropped after
   *  `UNTAKEN_MS`. */
  at: number;
}

const KEY = "agent-ide-scm-detail";
/** How long a click that no window took still counts. The window that shows a
 *  request takes it out of storage, so this bounds only one that was left
 *  there: the window never came, or the app quit before it was ready. It is
 *  minutes because a window on a busy machine can need most of a minute to be
 *  ready, and a click must not be lost to that. */
const UNTAKEN_MS = 5 * 60_000;

function publishScmDetail(request: Omit<ScmDetailRequest, "at">) {
  try {
    localStorage.setItem(KEY, JSON.stringify({ ...request, at: Date.now() }));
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
 *  window, or of one made while it was loading. It is taken out of storage,
 *  so the window gets it however long it took to be ready, and a window opened
 *  later by other means starts without it. */
export function consumeFreshScmDetail(): ScmDetailRequest | null {
  const request = parse(localStorage.getItem(KEY));
  localStorage.removeItem(KEY);
  if (!request || Date.now() - request.at > UNTAKEN_MS) return null;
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
    if (localStorage.getItem(KEY) === event.newValue) localStorage.removeItem(KEY);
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
