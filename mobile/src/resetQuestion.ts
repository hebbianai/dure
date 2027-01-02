import { onAndroid } from "./devicePlatform";
import { t } from "./i18n";

/**
 * What Reset device asks first. On Android the system erases all that the app
 * keeps and ends it (`device_reset.rs`), so the question says that Dure closes.
 */
export function resetQuestion(hosts: number, userAgent: string = navigator.userAgent): string {
  const goes = t("호스트 {count}개, 기기 키, 명령 기록과 설정이 삭제됩니다. 되돌릴 수 없습니다.", { count: hosts });
  return onAndroid(userAgent) ? `${goes} ${t("settings.reset.closesDure")}` : goes;
}
