// Credential-shaped text in words a person sees or a report keeps. One owner
// for the patterns: error reports (errorIncident) and the native diagnostics
// Settings shows (providerPreflightStatus) both redact through it.

export const REDACTED = "[redacted]";

// A value a token rule already replaced (`KEY=[redacted]`) is taken whole, so
// no stray bracket is left behind.
const CREDENTIAL_ASSIGNMENT =
  /(["']?)(password|passwd|secret|token|api[_-]?key|access[_-]?token|refresh[_-]?token|authorization|cookie|credential)\1(\s*[:=]\s*)(?:"[^"\n]*"|'[^'\n]*'|\[redacted\]|[^\s,;}\]]+)/gi;

/** `text` with bearer and basic credentials, well-known token shapes, JWTs
 *  and credential assignments (`token=…`, `"password": "…"`) replaced by
 *  `[redacted]`. Everything else, paths included, stays as it was. */
export function redactCredentials(text: string): string {
  return text
    .replace(/\b(?:Bearer|Basic)\s+[A-Za-z0-9._~+/=-]+/gi, REDACTED)
    .replace(
      /\b(?:sk-[A-Za-z0-9_-]{8,}|gh[pousr]_[A-Za-z0-9]{8,}|xox[baprs]-[A-Za-z0-9-]{8,})\b/g,
      REDACTED,
    )
    .replace(/\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b/g, REDACTED)
    .replace(
      CREDENTIAL_ASSIGNMENT,
      (_match, quote: string, key: string, separator: string) =>
        `${quote}${key}${quote}${separator}"${REDACTED}"`,
    );
}
