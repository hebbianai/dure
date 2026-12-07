import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { describe, expect, it, vi } from "vitest";
import { resolveAgentRunAccount } from "../cli/lib/agent-run.mjs";
import { AppControlClientError } from "../cli/lib/app-control-client.mjs";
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
  it("accepts a registered account the app does not list, as runs switch-account does", async () => {
    expect(await resolveAgentRunAccount({descriptor,providerId:"codex",backendProfileId:"local",account:"recovery-ref",
      backend,requestBackend,requestClient:unknownToApp})).toEqual({kind:"credential_reference",reference_id:"recovery-ref",credential_generation:"generation-2"});
    expect(requestBackend).toHaveBeenCalledWith(backend.profile,{operation:"provider_recovery.get",
      requiredCapabilities:["account_recovery.v1"],body:{schemaVersion:1,providerId:"codex"}},backend.transportOptions);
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
  /** A backend profile and the accounts it answers with. */
  const backendWith=(id,{profiles=[registered("acc-work"),registered("acc-home")],signedIn={},selectedAccounts,...rest}={}) => ({
    profile:{id,transport:{kind:"ssh"},expected:{capabilities:["account_recovery.login_observation.v1"]}},transportOptions:{},
    result:{schemaVersion:1,profiles,selectedAccounts,policy:{accounts:[{profile:registered("acc-work"),name:"Work"}]},
      logins:profiles.map(({referenceId,credentialGeneration}) => ({credentialGeneration,signedIn:signedIn[referenceId] ?? true})),...rest}});
  const resolve=(target,{appBackend,...options}={}) => {
    const requestBackend=vi.fn(async (profile) => {
      const {result}=[target,appBackend].find((backend) => backend?.profile===profile);
      if (result instanceof Error) throw result;
      return {result};
    });
    const resolveAppBackend=vi.fn(async () => appBackend);
    return {requestBackend,resolveAppBackend,resolved:resolveAgentRunAccount({descriptor:closedApp,providerId:"codex",
      backendProfileId:target.profile.id,backend:target,requestBackend,resolveAppBackend,requestClient:closed,...options})};
  };
  const work={kind:"credential_reference",reference_id:"acc-work",credential_generation:"generation-acc-work"};

  it("uses the account this app channel last selected", async () => {
    const {resolved,requestBackend,resolveAppBackend}=resolve(backendWith("local",
      {selectedAccounts:[selected("acc-home","dev-feature"),selected("acc-work")]}));
    expect(await resolved).toEqual(work);
    expect(requestBackend).toHaveBeenCalledTimes(1);
    expect(resolveAppBackend).not.toHaveBeenCalled();
  });
  it.each([[[]],[[selected("acc-home","dev-feature")]]])("uses the provider default when this app selected none: %j", async (selectedAccounts) => {
    expect(await resolve(backendWith("local",{selectedAccounts})).resolved).toEqual({kind:"provider_default"});
  });
  it.each([
    ["is signed out",{signedIn:{"acc-work":false}}],
    ["is signed out",{signedOut:[{profile:registered("acc-work")}]}],
    ["is not registered",{profiles:[registered("acc-home")]}],
    ["has no usable profile directory",{logins:[{credentialGeneration:"generation-acc-home",signedIn:true}]}],
  ])("refuses a last-selected account that %s instead of using another login", async (reason,state) => {
    const error=await resolve(backendWith("local",{selectedAccounts:[selected("acc-work")],...state})).resolved.catch((caught) => caught);
    expect(error).toMatchObject({code:"agent_launch_account_unavailable"});
    expect(error.message).toContain(reason==="is not registered" ? `acc-work, ${reason} on backend local` : `Work, ${reason} on backend local`);
    expect(error.message).toContain("--account default");
    expect(error.message).toContain("dure accounts list codex --backend local");
  });
  it("accepts a login whose sign-in the backend cannot observe", async () => {
    expect(await resolve(backendWith("local",{selectedAccounts:[selected("acc-work")],logins:undefined})).resolved).toEqual(work);
  });
  it("starts a Run on another backend on the account this computer's app selected", async () => {
    const appBackend=backendWith("local",{selectedAccounts:[selected("acc-work")]});
    const remote=backendWith("vm",{profiles:[registered("acc-work","generation-vm")],selectedAccounts:[]});
    expect(await resolve(remote,{appBackend}).resolved).toEqual({...work,credential_generation:"generation-vm"});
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
  it("is described by dure run --help", () => {
    const help=execFileSync(process.execPath,[fileURLToPath(new URL("../cli/dure.mjs",import.meta.url)),"run","--help"],{encoding:"utf8"});
    expect(help.replace(/\s+/gu," ")).toContain("While the app is closed it uses the account the app last selected, or the provider's default login");
  });
});
