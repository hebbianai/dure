/** Which phone platform this copy of Dure runs on, from its web view's user agent. */
export function onAndroid(userAgent: string): boolean {
  return /Android/i.test(userAgent);
}
