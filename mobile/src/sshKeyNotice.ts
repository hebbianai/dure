/**
 * What the pairing and SSH key screens say about this phone's SSH private
 * key: the platform's store that keeps it (`identity_store.rs`), and that it
 * is a software key, not one held in the Secure Enclave or the Keystore.
 *
 * Each phone reads only its own platform's sentence. The plain file a phone
 * falls back to when its store fails is left out, as `identity_store.rs`
 * records.
 */

import { onAndroid } from "./devicePlatform";
import { t } from "./i18n";

export function sshKeyStorageNotice(userAgent: string = navigator.userAgent): string {
  return t(onAndroid(userAgent) ? "sshKey.storage.android" : "sshKey.storage.iphone");
}
