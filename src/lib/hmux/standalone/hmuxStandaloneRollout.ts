import { BACKEND_FEATURES, backendSupports } from "@/lib/ipc";

/** Whether this backend can create an ordinary standalone Hmux shell. A new
 *  local terminal is always Hmux-backed; there is no PTY path to fall back to. */
export async function hmuxStandaloneReady(): Promise<boolean> {
  return backendSupports(BACKEND_FEATURES.hmuxStandaloneTerminalSurface);
}

/** Whether this backend can create an ordinary shell directly in the managed
 *  controller posture, the first choice for a new local terminal. */
export async function hmuxManagedShellReady(): Promise<boolean> {
  return backendSupports(BACKEND_FEATURES.hmuxManagedShell);
}

/** 같은 자리(key)에 대한 생성 요청을 하나로 합친다.
 *  React StrictMode는 마운트 effect를 두 번 돌리는데, Hmux 세션 id는 호스트가
 *  만들어주므로 legacy처럼 결정적 id로 합칠 수가 없다 — 진행 중인 생성 약속을
 *  재사용해 프로바이더가 두 개 뜨는 것을 막는다. */
const inFlight = new Map<string, Promise<unknown>>();
const SETTLED_GRACE_MS = 5000;

export function createStandaloneOnce<T>(key: string, run: () => Promise<T>): Promise<T> {
  const existing = inFlight.get(key) as Promise<T> | undefined;
  if (existing) return existing;
  const started = run();
  inFlight.set(key, started);
  // 성공한 생성은 잠시 더 들고 있는다 — 두 번째 마운트가 약속이 끝난 뒤에 와도
  // 같은 세션을 재사용하도록. 실패는 즉시 비워 재시도를 막지 않는다.
  void started.then(
    () => setTimeout(() => inFlight.delete(key), SETTLED_GRACE_MS),
    () => inFlight.delete(key),
  );
  return started;
}

/** 테스트·재시작용 — 진행 중 기록을 비운다. */
export function resetStandaloneCreateTracking() {
  inFlight.clear();
}
