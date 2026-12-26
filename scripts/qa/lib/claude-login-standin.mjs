import { execFileSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { once } from "node:events";
import fs from "node:fs";
import { createServer } from "node:http";
import { createServer as createTlsServer } from "node:https";
import path from "node:path";

const API_HOST = "api.anthropic.com";
/** Where Claude signs in. Its onboarding asks both hosts for `hello` first and
 * exits where one doesn't answer. */
const HOSTS = [API_HOST, "platform.claude.com"];

/** Signed-in Claude Code logins that no real account backs, and the API host
 * they sign in to. Claude Code ties a conversation to its login only on the
 * provider's own host, so a custom base URL can't stand in here: a local proxy
 * answers that host with a throwaway certificate and refuses every other one,
 * and nothing reaches the network.
 *
 * `answer(body, login, response)` serves each Messages request, with the name
 * of the login that sent it. `features` are the feature flags the host serves. */
export async function startClaudeLoginStandin({ root, features = {}, answer }) {
  const directory = path.join(root, "claude-login-standin");
  fs.mkdirSync(directory, { mode: 0o700 });
  const [key, certificate, config] = ["key.pem", "cert.pem", "cert.cnf"].map((name) => path.join(directory, name));
  fs.writeFileSync(config, `[req]
distinguished_name=name
x509_extensions=extensions
prompt=no
[name]
CN=Dure QA stand-in
[extensions]
basicConstraints=critical,CA:TRUE
subjectAltName=${HOSTS.map((host) => `DNS:${host}`).join(",")}
`);
  execFileSync("openssl", ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2",
    "-keyout", key, "-out", certificate, "-config", config], { stdio: "ignore" });

  const logins = new Map();
  const json = (response, status, value) =>
    response.writeHead(status, { "content-type": "application/json" }).end(JSON.stringify(value));
  const api = createTlsServer({ key: fs.readFileSync(key), cert: fs.readFileSync(certificate) }, (request, response) => {
    let raw = "";
    request.on("data", (bytes) => { raw += bytes; });
    request.on("end", () => {
      const login = logins.get((request.headers.authorization ?? "").replace(/^Bearer /u, ""));
      if (request.url.endsWith("/hello")) return json(response, 200, { message: "hello" });
      if (request.url.startsWith("/api/eval/")) {
        return json(response, 200, { experiments: [], features:
          Object.fromEntries(Object.entries(features).map(([name, value]) => [name, { defaultValue: value }])) });
      }
      if (request.url.startsWith("/api/oauth/profile") && login) return json(response, 200, login.profile);
      if (request.url.startsWith("/v1/messages/count_tokens")) return json(response, 200, { input_tokens: 1 });
      if (!request.url.startsWith("/v1/messages") || !login) return json(response, 404, {});
      return answer(JSON.parse(raw), login.name, response);
    });
  });
  const proxy = createServer((_, response) => response.writeHead(403).end());
  proxy.on("connect", (request, socket) => {
    socket.on("error", () => socket.destroy());
    if (!HOSTS.some((host) => request.url === `${host}:443`)) return socket.end("HTTP/1.1 403 Forbidden\r\n\r\n");
    socket.write("HTTP/1.1 200 Connection Established\r\n\r\n");
    return api.emit("connection", socket);
  });
  proxy.listen(0, "127.0.0.1");
  await once(proxy, "listening");
  const address = `http://127.0.0.1:${proxy.address().port}`;

  return {
    /** What Claude Code needs in its environment to reach the stand-in. */
    environment: { HTTPS_PROXY: address, HTTP_PROXY: address, NODE_EXTRA_CA_CERTS: certificate },
    /** Signs `configDirectory` in as `name`, a personal plan in its own
     * organization, with `projects` trusted and no first-run question left.
     * Directories signed in with one name are the same login. */
    signIn(configDirectory, name, projects) {
      const accessToken = `fixture-access-${name}`;
      const known = logins.get(accessToken)?.profile;
      const accountUuid = known?.account.uuid ?? randomUUID();
      const organizationUuid = known?.organization.uuid ?? randomUUID();
      const emailAddress = `${name}@example.test`;
      const organizationName = `${emailAddress}'s Organization`;
      logins.set(accessToken, { name, profile: {
        account: { uuid: accountUuid, email: emailAddress, display_name: name, has_claude_max: true },
        organization: { uuid: organizationUuid, name: organizationName, organization_type: "claude_max",
          rate_limit_tier: "default_claude_max_5x", billing_type: "stripe_subscription" } } });
      fs.mkdirSync(configDirectory, { recursive: true, mode: 0o700 });
      const write = (file, value) =>
        fs.writeFileSync(path.join(configDirectory, file), JSON.stringify(value), { mode: 0o600 });
      write(".credentials.json", { claudeAiOauth: { accessToken, refreshToken: `fixture-refresh-${name}`,
        expiresAt: Date.now() + 30 * 86_400_000, scopes: ["user:inference", "user:profile"],
        subscriptionType: "max", rateLimitTier: "default_claude_max_5x", accountUuid, organizationUuid } });
      write(".claude.json", { hasCompletedOnboarding: true, theme: "light", autoUpdates: false,
        cachedGrowthBookFeatures: features,
        oauthAccount: { accountUuid, organizationUuid, emailAddress, organizationName,
          organizationType: "claude_max", organizationRole: "admin", profileFetchedAt: Date.now() },
        projects: Object.fromEntries(projects.map((project) => [project,
          { hasTrustDialogAccepted: true, hasCompletedProjectOnboarding: true }])) });
    },
    close() {
      proxy.close();
      proxy.closeAllConnections();
      api.closeAllConnections();
    },
  };
}
