import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { describe, expect, it, vi } from "vitest";
import { startPayload, startSupport } from "../cli/lib/agent-start-query.mjs";
import { selectCloudEnvironment } from "../cli/lib/run-cloud-environments.mjs";
import { canonicalNativeReceipt, request, succeededNativeReceipt } from "./fixtures/agent-spawn-receipts.mjs";
import { collectAgentRun, resolveAgentRunAccount } from "../cli/lib/agent-run.mjs";
import { AppControlClientError, requestAppControl } from "../cli/lib/app-control-client.mjs";
const descriptor={capabilities:["agent.launch_account_v1"]};
const profile={kind:"credential_reference",reference_id:"work",credential_generation:"generation-1"};
describe("Run account preference transport", () => {
  it("carries the exact account and backend and validates the returned generation", async () => {
    const requestClient=vi.fn(async () => ({ok:true,schemaVersion:1,executionProfile:profile}));
    expect(await resolveAgentRunAccount({descriptor,providerId:"claude",backendProfileId:"remote",account:"work",requestClient})).toEqual(profile);
    expect(requestClient).toHaveBeenCalledWith({descriptor,path:"/agent/launch-account",body:{providerId:"claude",backendProfileId:"remote",account:"work"}});
  });
  it.each([undefined, {capabilities:[]}])("supports old/headless clients with an explicit default policy", async (descriptor) => {
    expect(await resolveAgentRunAccount({descriptor,providerId:"claude"})).toEqual({kind:"provider_default"});
    await expect(resolveAgentRunAccount({descriptor,providerId:"claude",account:"work"})).rejects.toMatchObject({code:"client_account_unavailable"});
  });
  it.each([{kind:"provider_default"},{...profile,reference_id:"other"},{...profile,credential_generation:null},null])("does not silently change an explicit account: %j", async (executionProfile) => {
    await expect(resolveAgentRunAccount({descriptor,providerId:"claude",account:"work",requestClient:async () => ({ok:true,schemaVersion:1,executionProfile})})).rejects.toMatchObject({code:"client_account_response_invalid"});
  });
});
describe("Run account selection on the backend registry", () => {
  const backend={profile:{id:"local"},transportOptions:{}};
  const registered={schemaVersion:1,providerId:"codex",referenceId:"recovery-ref",credentialGeneration:"generation-2"};
  const requestBackend=vi.fn(async () => ({result:{schemaVersion:1,profiles:[registered],
    policy:{accounts:[{profile:registered,name:"Work"}]}}}));
  const unknownToApp=async () => { throw new AppControlClientError("agent_launch_account_unavailable","credential reference is unavailable for codex: recovery-ref"); };
  it("explains why a named local account cannot start on Windows even with an empty registry", async () => {
    const options = { platform: "win32", providerId: "antigravity",
      backend: { profile: { id: "local", transport: { kind: "local" } } },
      requestBackend: async () => ({ result: { schemaVersion: 1, profiles: [] } }) };
    await expect(resolveAgentRunAccount({ ...options, account: "Work" })).rejects.toMatchObject({
      code: "credential_multiple_accounts_unsupported",
      message: "On Windows, only Codex and Claude can have more than one account for now. Other agents use this computer's sign-in. " +
        "Run the command again without --account.",
    });
    for (const account of ["default", undefined]) {
      expect(await resolveAgentRunAccount({ ...options, account })).toEqual({ kind: "provider_default" });
    }
  });
  it("resolves a named Codex account of this computer on Windows", async () => {
    const local = { profile: { id: "local", transport: { kind: "local" } } };
    expect(await resolveAgentRunAccount({ platform: "win32", backend: local, providerId: "codex",
      account: "Work", requestBackend })).toMatchObject({ reference_id: "recovery-ref" });
  });
  it("still resolves an SSH backend's named account from Windows", async () => {
    const remote = { profile: { id: "vm", transport: { kind: "ssh_stdio" } } };
    expect(await resolveAgentRunAccount({ platform: "win32", backend: remote, providerId: "codex",
      account: "Work", requestBackend })).toEqual({
      kind: "credential_reference", reference_id: "recovery-ref", credential_generation: "generation-2",
    });
  });
  it("accepts a registered account the app does not list, as runs switch-account does", async () => {
    expect(await resolveAgentRunAccount({descriptor,providerId:"codex",backendProfileId:"local",account:"recovery-ref",
      backend,requestBackend,requestClient:unknownToApp})).toEqual({kind:"credential_reference",reference_id:"recovery-ref",credential_generation:"generation-2"});
    expect(requestBackend).toHaveBeenCalledWith(backend.profile,{operation:"provider_recovery.get",
      requiredCapabilities:["account_recovery.v1"],body:{schemaVersion:1,providerId:"codex"}},backend.transportOptions);
  });
  it("names the backend's own failure instead of asking for a connected app", async () => {
    const error=Object.assign(new Error("the Hmux discovery root is missing"),{code:"local_backend_hmux_discovery_root_invalid"});
    await expect(resolveAgentRunAccount({providerId:"codex",account:"Work",backend:{error},requestBackend})).rejects.toBe(error);
  });
  it("launches a registered account without a connected app", async () => {
    expect(await resolveAgentRunAccount({providerId:"codex",account:"recovery-ref",backend,requestBackend}))
      .toMatchObject({reference_id:"recovery-ref",credential_generation:"generation-2"});
  });
  it("lists usable accounts when neither the app nor the backend has the account", async () => {
    const error=await resolveAgentRunAccount({descriptor,providerId:"codex",account:"sssky",backend,requestBackend,
      requestClient:unknownToApp}).catch((caught) => caught);
    expect(error).toMatchObject({code:"agent_launch_account_unavailable"});
    expect(error.message).toContain("Usable accounts: Work.");
    expect(error.message).toContain("dure recovery get codex --backend local");
  });
  // #2659: the backend keeps the name a person gave the login; the policy's older name no longer selects it.
  it("selects a login by the name its backend keeps for it", async () => {
    const named=vi.fn(async () => ({result:{schemaVersion:1,profiles:[registered],
      policy:{accounts:[{profile:registered,name:"Work"}]},names:[{credentialGeneration:"generation-2",name:"Office"}]}}));
    for (const account of ["Office","office"]) {
      expect(await resolveAgentRunAccount({descriptor,providerId:"codex",account,backend,requestBackend:named,
        requestClient:unknownToApp})).toEqual({kind:"credential_reference",reference_id:"recovery-ref",credential_generation:"generation-2"});
    }
    const error=await resolveAgentRunAccount({descriptor,providerId:"codex",account:"Work",backend,requestBackend:named,
      requestClient:unknownToApp}).catch((caught) => caught);
    expect(error).toMatchObject({code:"agent_launch_account_unavailable"});
    expect(error.message).toContain("Usable accounts: Office.");
  });
  // #908: an app that accepts and closes connections must not stop a Run whose account the backend holds.
  const unreachable=async () => { throw new AppControlClientError("client_request_failed","Dure client request failed: fetch failed"); };
  it("launches a registered account when the app cannot be reached", async () => {
    expect(await resolveAgentRunAccount({descriptor,providerId:"codex",account:"recovery-ref",backend,requestBackend,
      requestClient:unreachable})).toEqual({kind:"credential_reference",reference_id:"recovery-ref",credential_generation:"generation-2"});
  });
  it("does not mask an app connection failure when the backend cannot resolve the account", async () => {
    await expect(resolveAgentRunAccount({descriptor,providerId:"codex",account:"app-only",backend,requestBackend,
      requestClient:unreachable})).rejects.toMatchObject({code:"client_request_failed"});
    await expect(resolveAgentRunAccount({descriptor,providerId:"codex",account:"recovery-ref",requestClient:unreachable}))
      .rejects.toMatchObject({code:"client_request_failed"});
  });
});
// #1376: the app publishes its selection to its own backend for Runs started while it is closed.
describe("Run account while the app is closed", () => {
  const closedApp={...descriptor,channel:"stable"};
  const closed=async () => { throw new AppControlClientError("client_request_failed","Dure client request failed: fetch failed"); };
  const registered=(referenceId,credentialGeneration=`generation-${referenceId}`) =>
    ({schemaVersion:1,providerId:"codex",referenceId,credentialGeneration});
  const selected=(referenceId,appChannel="stable") => ({appChannel,referenceId});
  /** A backend profile and the accounts it answers with. Like the backend, it
   * observes only the logins a request asks for. */
  const backendWith=(id,{profiles=[registered("acc-work"),registered("acc-home")],signedIn={},selectedAccounts,logins,whenObserved,...rest}={}) => ({whenObserved,
    profile:{id,transport:{kind:"ssh"},expected:{capabilities:["account_recovery.login_observation.v1"]}},transportOptions:{},
    result:{schemaVersion:1,profiles,selectedAccounts,policy:{accounts:[{profile:registered("acc-work"),name:"Work"}]},...rest},
    logins:logins ?? profiles.map(({referenceId,credentialGeneration}) => ({referenceId,credentialGeneration,signedIn:signedIn[referenceId] ?? true}))});
  const resolve=(target,{appBackend,...options}={}) => {
    const requestBackend=vi.fn(async (profile,{body}) => {
      const {result,logins,whenObserved}=[target,appBackend].find((backend) => backend?.profile===profile);
      if (result instanceof Error) throw result;
      return {result:body.observeLogins || body.observeLogin
        ? {...result,...whenObserved,logins:logins.filter(({referenceId}) => body.observeLogins || referenceId===body.observeLogin)} : result};
    });
    const resolveAppBackend=vi.fn(async () => appBackend);
    return {requestBackend,resolveAppBackend,
      /** Which backend was read, and which logins it was asked to observe. */
      reads:() => requestBackend.mock.calls.map(([{id},{body:{schemaVersion:_,providerId:__,...observation}}]) => [id,observation]),
      resolved:resolveAgentRunAccount({descriptor:closedApp,providerId:"codex",
        backendProfileId:target.profile.id,backend:target,requestBackend,resolveAppBackend,requestClient:closed,...options})};
  };
  const work={kind:"credential_reference",reference_id:"acc-work",credential_generation:"generation-acc-work"};

  const slow = async () => {
    throw new AppControlClientError("frontend_timeout", "Dure did not claim the pane request");
  };
  it("observes the last selected account when the app times out", async () => {
    const { resolved, reads } = resolve(backendWith("local", { selectedAccounts: [selected("acc-work")] }),
      { requestClient: slow });
    expect(await resolved).toEqual(work);
    expect(reads()).toEqual([["local", {}], ["local", { observeLogin: "acc-work" }]]);
  });
  it.each([undefined, "app-only"])("explains a slow app when the backend cannot confirm account %s", async (account) => {
    const { resolved } = resolve(backendWith("local"), { account, requestClient: slow });
    await expect(resolved).rejects.toMatchObject({
      code: "frontend_timeout", message: expect.stringContaining("app did not answer in time"),
    });
    await expect(resolved).rejects.not.toThrow(/pane request/);
  });
  it("keeps the reason a slow app's last selection cannot be used", async () => {
    const target = backendWith("local", { selectedAccounts: [selected("acc-work")], signedIn: { "acc-work": false } });
    await expect(resolve(target, { requestClient: slow }).resolved).rejects.toMatchObject({
      code: "agent_launch_account_unavailable", message: expect.stringMatching(/app did not answer in time.*Work, is signed out/),
    });
  });
  it("explains both the slow app and a failed target backend lookup", async () => {
    const appBackend = backendWith("local", { selectedAccounts: [selected("acc-work")] });
    const failure = Object.assign(new Error("Target unreachable"), { code: "backend_transport_unavailable" });
    const target = { ...backendWith("vm"), result: failure };
    await expect(resolve(target, { appBackend, requestClient: slow }).resolved).rejects.toMatchObject({
      code: failure.code, message: expect.stringMatching(/app did not answer in time.*Target unreachable/),
    });
  });
  it("explains both the slow app and an invalid registry reply", async () => {
    const target = backendWith("local", { profiles: [registered("acc-work", "")] });
    await expect(resolve(target, { account: "acc-work", requestClient: slow }).resolved).rejects.toMatchObject({
      code: "agent_launch_account_profiles_invalid", message: expect.stringMatching(/app did not answer in time.*invalid/),
    });
  });
  it("honors a refusal even when the backend has the named account", async () => {
    const requestClient = async () => { throw new AppControlClientError("client_request_refused", "refused"); };
    const { resolved, requestBackend } = resolve(backendWith("local"), { account: "acc-work", requestClient });
    await expect(resolved).rejects.toMatchObject({ code: "client_request_refused" });
    expect(requestBackend).not.toHaveBeenCalled();
  });

  it("uses the account this app channel last selected, observing only its login", async () => {
    const {resolved,reads,resolveAppBackend}=resolve(backendWith("local",
      {selectedAccounts:[selected("acc-home","dev-feature"),selected("acc-work")]}));
    expect(await resolved).toEqual(work);
    expect(reads()).toEqual([["local",{}],["local",{observeLogin:"acc-work"}]]);
    expect(resolveAppBackend).not.toHaveBeenCalled();
  });
  it.each([[[]],[[selected("acc-home","dev-feature")]]])("uses the provider default without observing a login when this app selected none: %j", async (selectedAccounts) => {
    const {resolved,reads}=resolve(backendWith("local",{selectedAccounts}));
    expect(await resolved).toEqual({kind:"provider_default"});
    expect(reads()).toEqual([["local",{}]]);
    const remote=resolve(backendWith("vm",{selectedAccounts:[]}),{appBackend:backendWith("local",{selectedAccounts})});
    expect(await remote.resolved).toEqual({kind:"provider_default"});
    expect(remote.reads()).toEqual([["local",{}]]);
  });
  it.each([
    ["is signed out",{signedIn:{"acc-work":false}}],
    ["is signed out",{signedOut:[{profile:registered("acc-work")}]}],
    ["is not registered",{profiles:[registered("acc-home")]}],
    ["has no usable profile directory",{logins:[{referenceId:"acc-home",credentialGeneration:"generation-acc-home",signedIn:true}]}],
  ])("refuses a last-selected account that %s instead of using another login", async (reason,state) => {
    const error=await resolve(backendWith("local",{selectedAccounts:[selected("acc-work")],...state})).resolved.catch((caught) => caught);
    expect(error).toMatchObject({code:"agent_launch_account_unavailable"});
    expect(error.message).toContain(reason==="is not registered" ? `acc-work, ${reason} on backend local` : `Work, ${reason} on backend local`);
    expect(error.message).toContain("--account default");
    expect(error.message).toContain("dure accounts list codex --backend local");
  });
  it("starts on a login signed in again since an agent found it signed out", async () => {
    const signedOut=[{profile:registered("acc-work"),signedOutAtMs:1}];
    const {resolved,reads}=resolve(backendWith("local",{selectedAccounts:[selected("acc-work")],signedOut,whenObserved:{signedOut:[]}}));
    expect(await resolved).toEqual(work);
    expect(reads()).toEqual([["local",{}],["local",{observeLogin:"acc-work"}]]);
    // A backend that cannot observe one login has only the report, so the refusal says how to start anyway.
    const error=await resolve(backendWith("vm",{signedOut}),{appBackend:backendWith("local",{selectedAccounts:[selected("acc-work")]})})
      .resolved.catch((caught) => caught);
    expect(error.message).toContain("Work, is signed out on backend vm");
    expect(error.message).toContain("If it is signed in again, start on it with --account acc-work.");
  });
  it("uses the record when another app has taken the closed app's port", async () => {
    const otherApp=(request) => requestAppControl({...request,fetchImpl:async () => new Response(
      JSON.stringify({ok:false,error:{code:"unauthorized",message:"invalid bearer token"}}),{status:401})});
    const options={descriptor:{...closedApp,port:6767,token:"closed-app"},requestClient:otherApp};
    const target=backendWith("local",{selectedAccounts:[selected("acc-work")]});
    expect(await resolve(target,options).resolved).toEqual(work);
    const explicit=await resolve(target,{...options,account:"acc-home"}).resolved;
    expect(explicit.reference_id).toBe("acc-home");
  });
  it("accepts a login whose sign-in the backend cannot observe", async () => {
    expect(await resolve(backendWith("local",{selectedAccounts:[selected("acc-work")],
      logins:[{referenceId:"acc-work",credentialGeneration:"generation-acc-work",signedIn:null}]})).resolved).toEqual(work);
  });
  it("starts a Run on another backend on the account this computer's app selected", async () => {
    const appBackend=backendWith("local",{selectedAccounts:[selected("acc-work")]});
    const remote=backendWith("vm",{profiles:[registered("acc-work","generation-vm")],selectedAccounts:[]});
    const started=resolve(remote,{appBackend});
    expect(await started.resolved).toEqual({...work,credential_generation:"generation-vm"});
    expect(started.reads()).toEqual([["local",{}],["vm",{}],["vm",{observeLogin:"acc-work"}]]);
    // A backend from before selections cannot observe one login, so it is not asked to.
    const older=resolve(backendWith("vm",{signedIn:{"acc-work":false}}),{appBackend});
    expect(await older.resolved).toEqual(work);
    expect(older.reads()).toEqual([["local",{}],["vm",{}]]);
    const missing=await resolve(backendWith("vm",{profiles:[],selectedAccounts:[]}),{appBackend}).resolved.catch((caught) => caught);
    expect(missing.message).toContain("Work, is not registered on backend vm");
  });
  it.each([
    ["records no selections",backendWith("local")],
    ["does not answer",{...backendWith("local"),result:new Error("offline")}],
  ])("stops the Run when the app's backend %s", async (_,target) => {
    await expect(resolve(target).resolved).rejects.toMatchObject({code:"client_request_failed"});
  });
  it("leaves the account to an app that answers", async () => {
    const refusal=async () => { throw new AppControlClientError("agent_launch_account_unavailable","credential reference is unavailable"); };
    const {resolved,requestBackend}=resolve(backendWith("local",{selectedAccounts:[selected("acc-work")]}),{requestClient:refusal});
    await expect(resolved).rejects.toMatchObject({code:"agent_launch_account_unavailable"});
    expect(requestBackend).not.toHaveBeenCalled();
  });
  it("says what to choose when the app's selected account has no folder on the Run's backend (#3523)", async () => {
    // The backend's own words for the registration the app asked it for.
    const notThere = async () => { throw new AppControlClientError("agent_launch_account_unavailable", "provider_credential_profile_unavailable"); };
    const { resolved, requestBackend } = resolve(backendWith("vm"), { requestClient: notThere });
    await expect(resolved).rejects.toMatchObject({ code: "agent_launch_account_unavailable",
      message: "The codex account selected in the app has no usable profile directory on backend vm. Nothing was started. " +
        "Choose an account with --account (dure accounts list codex --backend vm shows them), or use the provider's own login with --account default." });
    expect(requestBackend).not.toHaveBeenCalled();
  });
  it.each(["run", "recovery"])("%s help explains the lead’s account preference", (command) => {
    const help = execFileSync(process.execPath, [fileURLToPath(new URL("../cli/dure.mjs", import.meta.url)),
      command, "--help"], { encoding: "utf8" });
    expect(help.replace(/\s+/gu, " ")).toContain("prefers an account the lead isn’t using");
  });
  it("is described by dure run --help", () => {
    const help=execFileSync(process.execPath,[fileURLToPath(new URL("../cli/dure.mjs",import.meta.url)),"run","--help"],{encoding:"utf8"});
    expect(help.replace(/\s+/gu," ")).toContain("While the app is closed it uses the account the app last selected, or the provider's default login");
  });
});

describe("the environment for a Cloud Run", () => {
  const context = {
    backend: { profile: { expected: { capabilities: ["agent_spawn.cloud_environments.v1"] } } },
    executionProfile: { kind: "credential_reference", reference_id: "work", credential_generation: "generation-2" },
    projectId: "dure",
  };
  const saved = "org~asenvcfg_qa";
  it("never substitutes another environment for an ambiguous or unavailable name", async () => {
    const requestBackend = vi.fn().mockResolvedValueOnce({ result: { schemaVersion: 1,
      catalog: [{ id: saved, name: "Build" }, { id: "asenvcfg_two", name: "Build" }] } })
      .mockRejectedValueOnce(new Error("private details"));
    expect(await selectCloudEnvironment("Build", { ...context, requestBackend }))
      .toEqual({ error: expect.stringContaining("Several environments") });
    expect(await selectCloudEnvironment("Build", { ...context, requestBackend }))
      .toEqual({ error: expect.stringContaining("Could not list") });
  });
  it("remembers a project offline, forgets a removed entry and skips lookup for explicit overrides", async () => {
    const requestBackend = vi.fn().mockResolvedValueOnce({ result: { schemaVersion: 1, lastUsed: saved } })
      .mockResolvedValueOnce({ result: { schemaVersion: 1, lastUsed: saved, catalog: [] } });
    const select = (name) => selectCloudEnvironment(name, { ...context, requestBackend });
    expect(await select()).toEqual({ environmentId: saved });
    expect(await select()).toEqual({});
    expect(await select("default")).toEqual({});
    expect(await select(saved)).toEqual({ environmentId: saved });
    expect(requestBackend).toHaveBeenCalledTimes(2);
  });
});

describe("a new Run on a registered login at its limit", () => {
  const feature = "agent_spawn.account_choice.v1";
  const home = { kind: "credential_reference", reference_id: "home", credential_generation: "generation-2" };

  const weekly = { window: "weekly", scope: "Fable", resetsAtMs: new Date(2030, 0, 1, 9).getTime() };

  async function launch({
    limit = weekly, appSelected = true, noRecovery = false, chosen = profile, notice = "limit",
    alternative, older = false, source = profile, v2 = false, shared = false, lead = shared, providerId = "codex", v3 = false, reasonFields = {},
  } = {}) {
    const capabilities = ["agent_spawn.start.v1", "account_recovery.boundary.v1", ...(older ? [] : [feature]), ...(v2 ? ["agent_spawn.account_choice.v2"] : []), ...(v3 ? ["agent_spawn.account_choice.v3"] : [])];
    if (shared) capabilities.push("agent_spawn.host_check.v1");
    const parent = lead ? { agentId: "lead" } : undefined;
    let hostChecks = 0;
    const calls = [];
    const warn = vi.fn();
    const requestBackend = async (_, { operation, body, requiredCapabilities }) => {
      if (operation === "agent_spawn.host_check") {
        hostChecks++;
        return { result: { schemaVersion: 1, operationId: body.operationId, warnings: [{ code: "parent_account" }] } };
      }
      if (operation === "agent_recovery.pin.put") {
        return { result: { schemaVersion: 1, agentId: body.agentId, pinned: true, pinnedAtMs: 10 } };
      }
      calls.push({ body, requiredCapabilities });
      const receipt = body.prepareOnly ? canonicalNativeReceipt() : succeededNativeReceipt();
      receipt.plan.request.agentNameSupplied = true;
      receipt.plan.request.providerId = providerId;
      if (!body.prepareOnly) {
        receipt.completed[1].inputs.provider_id = providerId;
        receipt.completed[1].evidence.session.providerId = providerId;
      }
      if (parent) receipt.plan.request.parentAgent = parent;
      receipt.plan.request.executionProfile = body.prepareOnly ? chosen : body.executionProfile;
      return {
        backend: { id: "fixture", generation: "fixture-1", protocol: { major: 1, minor: 0 }, capabilities, observedAtMs: Date.now() },
        result: { schemaVersion: 1, receipt, place: { kind: "project", path: "/repo" }, conversation: null,
          ...(body.prepareOnly && notice ? { accountNotice: { reason: notice, ...(notice === "limit" ? { limit } : {}), ...reasonFields, ...(alternative ? { alternative } : {}) } } : {}) },
      };
    };
    const { report } = await collectAgentRun({ ...request({ providerId }), parent, newAgent: true, appSelected, noRecovery, warn, requestBackend,
      executionProfile: source, prompt: "never serialize this prompt",
      backend: { profile: { id: "remote", transport: { kind: "ssh" }, expected: { capabilities } } } });
    return { report, calls, warn, hostChecks };
  }

  it("requires the cloud writer and v2 together even with a registered login", () => {
    const capabilities = ["agent_spawn.start.v1", "agent_spawn.cloud_reader.v1", "agent_spawn.cloud.v1", feature];
    const support = () => startSupport({ expected: { capabilities } }, { kind: "cloud" }, "codex", "app_selected", profile);
    expect(support().accountChoice).toBeUndefined();
    capabilities.push("agent_spawn.account_choice.v2");
    expect(support().required).toEqual(capabilities.filter(cap => cap !== feature));
    expect(support().accountChoice).toBe("app_selected");
    capabilities.splice(2, 1);
    expect(support().unsupported.code).toBe("agent_spawn_start_unsupported");
  });

  it("accepts a journaled default only on a cloud retry without an environment ID", () => {
    const own = { kind: "provider_default" };
    const replay = (worktree) => startPayload({
      schemaVersion: 1, place: { kind: "project", path: "/repo" }, conversation: null,
      accountNotice: { reason: "planned" }, receipt: { plan: { request: { worktree, executionProfile: own } } },
    }, { executionProfile: profile, worktree }, true, (_, __, wanted) => ({ wanted }), "app_selected");
    expect(replay({ kind: "cloud" }).wanted.executionProfile).toEqual(own);
    expect(replay({ kind: "cloud", environmentId: "asenvcfg_qa" }).wanted.executionProfile).toEqual(profile);
    expect(replay({ kind: "project_root" }).wanted.executionProfile).toEqual(profile);
  });

  it("opts the provider default into v2 and leaves it exact on a v1 backend", async () => {
    const source = { kind: "provider_default" };
    const moved = await launch({ source, chosen: home, v2: true });
    expect(moved.calls[0].requiredCapabilities).toContain("agent_spawn.account_choice.v2");
    expect(moved.calls[1].body.executionProfile).toEqual(home);
    expect(moved.warn).toHaveBeenCalledWith("The default account is at its weekly limit for Fable until Tue 09:00. Using home for this Run.\n");
    const fixed = await launch({ source, chosen: source, appSelected: false, v2: true });
    expect(fixed.calls[0].body.accountChoice).toBe("fixed");
    expect(fixed.calls[1].body.executionProfile).toEqual(source);
    expect(fixed.warn.mock.calls[0][0]).toContain("Keeping the default account, as you chose it.");
    const older = await launch({ source, chosen: source, notice: null });
    expect(older.calls[0].body).not.toHaveProperty("accountChoice");
    expect(older.calls[1].body.executionProfile).toEqual(source);
  });

  it("applies the preview's exact account and explains it before starting and in JSON", async () => {
    const { report, calls, warn } = await launch({ chosen: home });
    expect(report.receipt?.state, JSON.stringify(report)).toBe("succeeded");
    expect(calls[0].requiredCapabilities).toContain(feature);
    expect(calls[0].body).toMatchObject({ accountChoice: "app_selected", executionProfile: profile, prepareOnly: true });
    expect(calls[1].body).toMatchObject({ executionProfile: home, prepareOnly: false });
    expect(calls[1].body).not.toHaveProperty("accountChoice");
    expect(warn).toHaveBeenCalledWith("work is at its weekly limit for Fable until Tue 09:00. Using home for this Run.\n");
    expect(report.hostWarnings[0].message).toBe(warn.mock.calls[0][0].trim());
  });

  it.each([
    ["explicit", { appSelected: false }, "fixed"],
    ["pinned", { noRecovery: true }, "fixed"],
    ["no alternative", {}, "app_selected"],
  ])("warns and keeps the account for %s", async (_, options, choice) => {
    const { report, calls, warn } = await launch(options);
    expect(report.receipt?.state, JSON.stringify(report)).toBe("succeeded");
    expect(calls[0].body.accountChoice).toBe(choice);
    expect(calls[1].body.executionProfile).toEqual(profile);
    const kept = choice === "fixed" ? "Keeping work, as you chose it." : "Keeping work.";
    expect(warn).toHaveBeenCalledWith(`work is at its weekly limit for Fable until Tue 09:00. ${kept} This Run may stop at its first answer.\n`);
  });

  it("names the available account without changing a fixed launch", async () => {
    const { report, calls, warn } = await launch({ appSelected: false, alternative: "home", limit: { window: "5h", resetsAtMs: weekly.resetsAtMs } });
    expect(report.receipt.state).toBe("succeeded");
    expect(calls[1].body.executionProfile).toEqual(profile);
    expect(warn).toHaveBeenCalledWith("work is at its 5-hour limit until Tue 09:00. Keeping work, as you chose it. Account home has room. Use --account home.\n");
  });

  it("explains sharing the lead’s account only when Dure chose the fallback", async () => {
    const { report, warn } = await launch({ chosen: home, shared: true });
    expect(warn).toHaveBeenCalledWith("work is at its weekly limit for Fable until Tue 09:00. " +
      "Using home, the lead’s account, because no other eligible account was known to have room.\n");
    expect(report.hostWarnings).toHaveLength(1);
    expect(report.hostWarnings[0].message).toBe(warn.mock.calls[0][0].trim());
    for (const options of [{ appSelected: false }, { notice: null }, { notice: "planned", chosen: home }]) {
      const kept = await launch({ ...options, shared: true });
      expect(kept.warn.mock.calls.flat().join("")).not.toContain("lead");
    }
  });

  it("names a Claude lead's account only for a new account change with a local lead", async () => {
    const run = async (options) => {
      const result = await launch({ shared: true, providerId: "claude", ...options });
      expect(result.report.receipt?.state, JSON.stringify(result.report)).toBe("succeeded");
      return result;
    };
    for (const options of [{}, { appSelected: false }, { chosen: home, notice: "planned" }, { chosen: home, lead: false }]) {
      const { hostChecks, warn } = await run(options);
      // An agent's Claude is checked for Code Mode; a person's isn't.
      expect(hostChecks).toBe(options.lead === false ? 0 : 1);
      expect(warn).toHaveBeenCalledOnce();
      expect(warn.mock.calls[0][0]).not.toContain("lead");
    }
    const { hostChecks, warn } = await run({ chosen: home });
    expect(hostChecks).toBe(1);
    expect(warn.mock.calls[0][0]).toContain("the lead’s account");
  });

  it("asks a v3 backend for the account to use first and says why it took it", async () => {
    const first = { v3: true, chosen: home, notice: "first" };
    const week = await launch({ ...first, reasonFields: { leftPercent: 43, resetsAtMs: weekly.resetsAtMs } });
    expect(week.report.receipt?.state, JSON.stringify(week.report)).toBe("succeeded");
    expect(week.calls[0].body.accountChoice).toBe("automatic");
    expect(week.calls[0].requiredCapabilities).toContain("agent_spawn.account_choice.v3");
    expect(week.calls[0].requiredCapabilities).not.toContain(feature);
    expect(week.calls[1].body.executionProfile).toEqual(home);
    expect(week.warn).toHaveBeenCalledWith("Using home for this Run: 43% left, its week ends Tue 09:00.\n");
    const undated = await launch({ ...first, reasonFields: { leftPercent: 43 } });
    expect(undated.warn).toHaveBeenCalledWith("Using home for this Run: 43% left.\n");
    const picked = await launch({ v3: true, appSelected: false, notice: null });
    expect(picked.calls[0].body.accountChoice).toBe("fixed");
    expect(picked.calls[0].requiredCapabilities).toContain(feature);
    for (const reasonFields of [{}, { leftPercent: 101 }, { leftPercent: 43, limit: weekly }]) {
      const invalid = await launch({ ...first, reasonFields });
      expect(invalid.report.error.code).toBe("backend_agent_spawn_payload_invalid");
      expect(invalid.calls).toHaveLength(1);
    }
  });

  it("tells a retry which login the plan already recorded", async () => {
    const { calls, warn } = await launch({ chosen: home, notice: "planned" });
    expect(calls[1].body.executionProfile).toEqual(home);
    expect(warn).toHaveBeenCalledWith("Using home for this Run, as when it was first sent.\n");
  });

  it("does not accept an unexplained switch, a changed pick or a new field from an older peer", async () => {
    for (const options of [{ notice: null }, { appSelected: false }, { older: true }, { notice: "unknown" }]) {
      const { report, calls } = await launch({ chosen: home, ...options });
      expect(report.error.code).toBe(options.older || options.notice === "unknown"
        ? "backend_agent_spawn_payload_invalid" : "backend_agent_spawn_identity_mismatch");
      expect(calls).toHaveLength(1);
    }
    for (const limit of [null, { ...weekly, resetsAtMs: 9e15 }, { ...weekly, scope: "bad\nname" }]) {
      const invalid = await launch({ chosen: home, limit });
      expect(invalid.report.error.code).toBe("backend_agent_spawn_payload_invalid");
      expect(invalid.calls).toHaveLength(1);
    }
    const { report, calls } = await launch({ older: true, notice: null });
    expect(report.receipt.state).toBe("succeeded");
    expect(calls[0].body).not.toHaveProperty("accountChoice");
  });
});
