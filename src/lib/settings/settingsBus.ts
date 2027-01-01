// 설정 다이얼로그를 특정 페이지로 여는 창-전역 이벤트 버스.
// settingsOpen 상태는 Sidebar 로컬이라 다른 컴포넌트(예: DesktopBar 사용량
// 배지)에서 직접 열 수 없다 — 가벼운 CustomEvent로 요청만 보낸다.

import type { PairedDevice } from "@/lib/ipc/system";
import type { Provider } from "@/types";

const OPEN_SETTINGS_EVENT = "dure:open-settings";
const CLOSE_SETTINGS_EVENT = "dure:close-settings";
const ASK_ABOUT_PHONE_EVENT = "dure:ask-about-phone";

/** A phone the person is asked about: this computer's, or the server's it is
 *  paired with. */
export interface PhoneToAllow extends PairedDevice {
  readonly server?: { readonly profileId: string; readonly name: string };
}

export interface OpenSettingsTarget {
  readonly server?: string;
  readonly provider?: Provider;
  readonly appConnectionId?: string;
  readonly appRuleId?: string;
  /** App project ID, before its folder is resolved to a Run project. */
  readonly readerProject?: string;
  /** Backend project ID to scroll/focus in "Accounts for each project". */
  readonly projectAccountsProject?: string;
}

/** Asks this window to open Settings on a page, the default one without a
 * name. False when the window has no Settings, as a separate session window. */
export function openSettingsPage(page?: string, target?: OpenSettingsTarget): boolean {
  return !window.dispatchEvent(
    new CustomEvent(OPEN_SETTINGS_EVENT, { detail: { page, target }, cancelable: true }),
  );
}

/** 설정 열기 요청 구독. 반환값은 해제 함수. */
export function onOpenSettings(
  cb: (page: string | undefined, target?: OpenSettingsTarget) => void,
): () => void {
  const handler = (e: Event) => {
    const detail = (e as CustomEvent<{ page?: string; target?: OpenSettingsTarget }>).detail;
    // Answered: openSettingsPage reads this as "this window has Settings".
    e.preventDefault();
    cb(detail?.page, detail?.target);
  };
  window.addEventListener(OPEN_SETTINGS_EVENT, handler);
  return () => window.removeEventListener(OPEN_SETTINGS_EVENT, handler);
}

/** Asks this window's Settings to close, as when something it lists opens
 * elsewhere in the window. */
export function closeSettings(): void {
  window.dispatchEvent(new CustomEvent(CLOSE_SETTINGS_EVENT));
}

/** Closes Settings and has the main window's card ask whether this phone may
 * answer for the person. The card alone writes the answer. */
export function askAboutPhone(phone: PhoneToAllow): void {
  closeSettings();
  window.dispatchEvent(new CustomEvent(ASK_ABOUT_PHONE_EVENT, { detail: phone }));
}

/** Subscribes the card to what {@link askAboutPhone} asks; returns the unsubscribe. */
export function onAskAboutPhone(cb: (phone: PhoneToAllow) => void): () => void {
  const handler = (e: Event) => cb((e as CustomEvent<PhoneToAllow>).detail);
  window.addEventListener(ASK_ABOUT_PHONE_EVENT, handler);
  return () => window.removeEventListener(ASK_ABOUT_PHONE_EVENT, handler);
}

/** Subscribes to close requests; returns the unsubscribe. */
export function onCloseSettings(cb: () => void): () => void {
  window.addEventListener(CLOSE_SETTINGS_EVENT, cb);
  return () => window.removeEventListener(CLOSE_SETTINGS_EVENT, cb);
}
