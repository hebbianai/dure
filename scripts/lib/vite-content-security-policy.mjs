import { randomBytes } from "node:crypto";
import { readFileSync } from "node:fs";

const REPORT_PATH = "/__csp_report";
const MAX_REPORT_BYTES = 64 * 1024;
const MAX_REPORTED_URL_LENGTH = 200;

/** `app.security.csp` of the Tauri config as directive → sources. */
function desktopPolicy(tauriConfigPath) {
  const csp = JSON.parse(readFileSync(tauriConfigPath, "utf8")).app?.security?.csp;
  if (!csp || typeof csp !== "object" || !csp["script-src"] || !csp["connect-src"]) {
    throw new Error(
      `${tauriConfigPath} must set app.security.csp as a directive map with script-src and connect-src`,
    );
  }
  return Object.fromEntries(
    Object.entries(csp).map(([directive, sources]) => [
      directive,
      typeof sources === "string" ? sources.split(/\s+/).filter(Boolean) : [...sources],
    ]),
  );
}

function serialize(policy) {
  return Object.entries(policy)
    .map(([directive, sources]) => [directive, ...sources].join(" "))
    .join("; ");
}

function bounded(value) {
  const text = String(value ?? "");
  return text.length <= MAX_REPORTED_URL_LENGTH
    ? text
    : `${text.slice(0, MAX_REPORTED_URL_LENGTH)}…`;
}

/** One line per violation from a `report-uri` body. */
function describeReport(body) {
  let report;
  try {
    report = JSON.parse(body)?.["csp-report"];
  } catch {
    report = undefined;
  }
  if (!report || typeof report !== "object") return "[csp-violation] unreadable report";
  const directive = report["effective-directive"] ?? report["violated-directive"];
  const source = report["source-file"]
    ? ` at ${bounded(report["source-file"])}:${report["line-number"] ?? "?"}`
    : "";
  return `[csp-violation] ${directive} blocked ${bounded(report["blocked-uri"])} in ${bounded(report["document-uri"])}${source}`;
}

/**
 * The desktop Content Security Policy is owned by `src-tauri/tauri.conf.json`,
 * and Tauri sends it with every bundled page. `tauri dev` loads pages from the
 * Vite dev server instead, so this plugin sends the same policy from there,
 * adding only what the dev server itself needs: a per-server nonce for Vite's
 * inline React refresh preamble (script-src), the dev server's HMR socket and
 * the dev endpoints named by `connectVariables` (connect-src), and a report
 * endpoint so violations in every window and frame reach `report`.
 */
export function createContentSecurityPolicyPlugin({
  tauriConfigPath,
  connectVariables,
  report,
}) {
  const policy = desktopPolicy(tauriConfigPath);
  const nonce = randomBytes(16).toString("base64");
  const connect = [];
  return {
    name: "dure-content-security-policy",
    apply: "serve",
    config: () => ({ html: { cspNonce: nonce } }),
    configResolved(config) {
      for (const name of connectVariables) {
        const value = config.env[name];
        if (value) connect.push(new URL(value).origin);
      }
    },
    configureServer(server) {
      server.middlewares.use(REPORT_PATH, (req, res) => {
        let body = "";
        req.on("data", (chunk) => {
          if (body.length < MAX_REPORT_BYTES) body += chunk;
        });
        req.on("end", () => {
          const line = describeReport(body);
          server.config.logger.warn(line);
          report(line);
          res.statusCode = 204;
          res.end();
        });
      });
      server.middlewares.use((req, res, next) => {
        const { host } = req.headers;
        const devPolicy = {
          ...policy,
          "script-src": [...policy["script-src"], `'nonce-${nonce}'`],
          "connect-src": [...policy["connect-src"], ...(host ? [`ws://${host}`] : []), ...connect],
          // Absolute, so frames whose base is about:srcdoc report here too.
          "report-uri": [host ? `http://${host}${REPORT_PATH}` : REPORT_PATH],
        };
        res.setHeader("Content-Security-Policy", serialize(devPolicy));
        next();
      });
    },
  };
}
