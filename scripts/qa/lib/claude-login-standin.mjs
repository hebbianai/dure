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
const SCOPES = ["user:inference", "user:profile"];
const accessTokenOf = (name) => `fixture-access-${name}`;

/** Signed-in Claude Code logins that no real account backs, and the API host
 * they sign in to. Claude Code ties a conversation to its login only on the
 * provider's own host, so a custom base URL can't stand in here: a local proxy
 * answers that host with a throwaway certificate and refuses every other one,
 * and nothing reaches the network.
 *
 * `answer(body, login, response)` serves each Messages request, with the name
 * of the login that sent it. `features` are the feature flags the host serves.
 * While `lost()`, no new connection reaches a host. */
export async function startClaudeLoginStandin({ root, features = {}, lost = () => false, answer }) {
  const directory = path.join(root, "claude-login-standin");
  fs.mkdirSync(directory, { mode: 0o700 });
  const [certificate, rootKey, key, request, served, config] = ["cert.pem", "root-key.pem", "key.pem", "request.pem",
    "served.pem", "cert.cnf"].map((name) => path.join(directory, name));
  fs.writeFileSync(config, `[req]
distinguished_name=name
x509_extensions=root
prompt=no
[name]
CN=Dure QA stand-in
[root]
basicConstraints=critical,CA:TRUE
[served]
basicConstraints=critical,CA:FALSE
subjectAltName=${HOSTS.map((host) => `DNS:${host}`).join(",")}
`);
  // Dure's own client refuses a root as a host's certificate, so it signs one.
  const openssl = (...options) => execFileSync("openssl", options, { stdio: "ignore" });
  openssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-keyout", rootKey, "-out", certificate, "-config", config);
  openssl("req", "-new", "-newkey", "rsa:2048", "-nodes", "-keyout", key, "-out", request, "-config", config, "-subj", "/CN=Dure QA host");
  openssl("x509", "-req", "-in", request, "-CA", certificate, "-CAkey", rootKey, "-set_serial", "1", "-days", "2",
    "-out", served, "-extfile", config, "-extensions", "served");

  const logins = new Map();
  const codes = new Map();
  const json = (response, status, value) =>
    response.writeHead(status, { "content-type": "application/json" }).end(JSON.stringify(value));
  const api = createTlsServer({ key: fs.readFileSync(key), cert: fs.readFileSync(served) }, (request, response) => {
    let raw = "";
    request.on("data", (bytes) => { raw += bytes; });
    request.on("end", () => {
      const login = logins.get((request.headers.authorization ?? "").replace(/^Bearer /u, ""));
      if (request.url.startsWith("/v1/oauth/token")) {
        const { code } = JSON.parse(raw);
        const signedIn = codes.get(code);
        codes.delete(code);
        if (!signedIn) return json(response, 400, { error: "invalid_grant" });
        const { account, organization } = signedIn.profile;
        return json(response, 200, { token_type: "Bearer", access_token: accessTokenOf(signedIn.name),
          refresh_token: `fixture-refresh-${signedIn.name}`, expires_in: 30 * 86_400, scope: SCOPES.join(" "),
          account: { uuid: account.uuid, email_address: account.email },
          organization: { uuid: organization.uuid, name: organization.name } });
      }
      if (request.url.startsWith("/api/oauth/claude_cli/roles") && login) {
        return json(response, 200, { organization_role: "admin", workspace_role: null,
          organization_name: login.profile.organization.name });
      }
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
    if (lost()) return socket.destroy();
    if (!HOSTS.some((host) => request.url === `${host}:443`)) return socket.end("HTTP/1.1 403 Forbidden\r\n\r\n");
    socket.write("HTTP/1.1 200 Connection Established\r\n\r\n");
    return api.emit("connection", socket);
  });
  proxy.listen(0, "127.0.0.1");
  await once(proxy, "listening");
  const address = `http://127.0.0.1:${proxy.address().port}`;

  /** The login `name`, a personal plan in its own organization. */
  function register(name) {
    const accessToken = accessTokenOf(name);
    if (!logins.has(accessToken)) {
      const email = `${name}@example.test`;
      logins.set(accessToken, { name, profile: {
        account: { uuid: randomUUID(), email, display_name: name, has_claude_max: true },
        organization: { uuid: randomUUID(), name: `${email}'s Organization`, organization_type: "claude_max",
          rate_limit_tier: "default_claude_max_5x", billing_type: "stripe_subscription" } } });
    }
    return { accessToken, profile: logins.get(accessToken).profile };
  }

  return {
    /** What Claude Code needs in its environment to reach the stand-in. */
    environment: { HTTPS_PROXY: address, HTTP_PROXY: address, NODE_EXTRA_CA_CERTS: certificate },
    /** Signs `configDirectory` in as `name`, a personal plan in its own
     * organization, with `projects` trusted and no first-run question left.
     * Directories signed in with one name are the same login. */
    signIn(configDirectory, name, projects) {
      const { accessToken, profile } = register(name);
      const { account: { uuid: accountUuid, email: emailAddress },
        organization: { uuid: organizationUuid, name: organizationName } } = profile;
      fs.mkdirSync(configDirectory, { recursive: true, mode: 0o700 });
      const write = (file, value) =>
        fs.writeFileSync(path.join(configDirectory, file), JSON.stringify(value), { mode: 0o600 });
      write(".credentials.json", { claudeAiOauth: { accessToken, refreshToken: `fixture-refresh-${name}`,
        expiresAt: Date.now() + 30 * 86_400_000, scopes: SCOPES,
        subscriptionType: "max", rateLimitTier: "default_claude_max_5x", accountUuid, organizationUuid } });
      write(".claude.json", { hasCompletedOnboarding: true, theme: "light", autoUpdates: false,
        cachedGrowthBookFeatures: features,
        oauthAccount: { accountUuid, organizationUuid, emailAddress, organizationName,
          organizationType: "claude_max", organizationRole: "admin", profileFetchedAt: Date.now() },
        projects: Object.fromEntries(projects.map((project) => [project,
          { hasTrustDialogAccepted: true, hasCompletedProjectOnboarding: true }])) });
    },
    /** A code a person can paste at Claude Code's own sign-in, once, to sign
     * in there as `name`. */
    signInCode(name) {
      register(name);
      const code = `fixture-code-${randomUUID()}`;
      codes.set(code, logins.get(accessTokenOf(name)));
      return code;
    },
    close() {
      proxy.close();
      proxy.closeAllConnections();
      api.closeAllConnections();
    },
  };
}
