import { describe, expect, it } from "vitest";
import type { SshConfigHost, SshHostConfig } from "@/types";
import {
  findRegisteredHost,
  learnsSshRoute,
  readLearnedSshRoute,
  sameSshHostAddress,
  sameSshHostPlace,
  sshConfigHostDraft,
  sshConfigHostId,
  sshConfigRoute,
} from "@/lib/ssh/sshConfigRegistration";

const configHost = (over: Partial<SshConfigHost> = {}): SshConfigHost => ({
  alias: "gate1",
  hostName: "10.0.0.1",
  ...over,
});

const registered = (over: Partial<SshHostConfig> = {}): SshHostConfig => ({
  id: "host-1",
  name: "gate1",
  host: "10.0.0.1",
  port: 22,
  user: "ubuntu",
  auth: "auto",
  ...over,
});

describe("sshConfigHostDraft", () => {
  it("User/Port가 없으면 로컬 사용자명과 22를 채운다", () => {
    expect(sshConfigHostDraft(configHost(), "kattpish")).toEqual({
      name: "gate1",
      sshConfigAlias: "gate1",
      followsSshConfig: true,
      host: "10.0.0.1",
      port: 22,
      user: "kattpish",
      auth: "auto",
      keyPath: undefined,
    });
  });

  it("IdentityFile이 있으면 키 인증으로 등록한다", () => {
    expect(
      sshConfigHostDraft(
        configHost({ user: "root", port: 2222, identityFile: "~/.ssh/id_ed25519" }),
        "kattpish",
      ),
    ).toEqual({
      name: "gate1",
      sshConfigAlias: "gate1",
      followsSshConfig: true,
      host: "10.0.0.1",
      port: 2222,
      user: "root",
      auth: "key",
      keyPath: "~/.ssh/id_ed25519",
    });
  });
});

it("compares a literal address in the form OpenSSH prints", () => {
  const at = (host: string) => ({ host, port: 22, user: "ubuntu" });
  for (const [written, printed] of [
    ["2001:0db8::5", "2001:db8::5"],
    ["FD00:0:0:0:0:0:0:5", "fd00::5"],
    ["DB.Corp", "db.corp"],
  ]) {
    expect(sameSshHostAddress(at(written), at(printed))).toBe(true);
  }
  expect(sameSshHostAddress(at("2001:db8::5"), at("2001:db8::6"))).toBe(false);
});

describe("findRegisteredHost", () => {
  const draft = sshConfigHostDraft(configHost({ user: "ubuntu" }), "kattpish");

  it("uses the SSH config alias as the route identity", () => {
    const match = registered({
      sshConfigAlias: "GATE1",
      followsSshConfig: true,
      host: "different.example",
      user: "other",
    });
    expect(findRegisteredHost([match], draft)).toBe(match);
  });

  it("finds an import that only records its alias while it is saved with the same address", () => {
    const imported = registered({ sshConfigAlias: "gate1" });
    expect(findRegisteredHost([imported], draft)).toBe(imported);
    const edited = registered({ sshConfigAlias: "gate1", host: "10.0.0.9" });
    expect(findRegisteredHost([edited], draft)).toBeUndefined();
    const following = registered({ id: "host-2", sshConfigAlias: "gate1", followsSshConfig: true });
    expect(findRegisteredHost([edited, imported, following], draft)).toBe(following);
  });

  it("does not collapse different config routes with the same endpoint", () => {
    const otherRoute = registered({
      name: "other",
      sshConfigAlias: "through-other-bastion",
    });
    expect(findRegisteredHost([otherRoute], draft)).toBeUndefined();
  });

  it("backfills an exact pre-provenance import after explicit selection", () => {
    const legacy = registered();
    expect(findRegisteredHost([legacy], draft)).toBe(legacy);
  });

  it("does not backfill a legacy row after its endpoint diverged", () => {
    expect(findRegisteredHost([registered({ port: 2222 })], draft)).toBeUndefined();
  });

  it("빈 목록에서는 아무것도 찾지 않는다", () => {
    expect(findRegisteredHost([], draft)).toBeUndefined();
  });
});

it("derives one stable id from a config alias across app windows", () => {
  expect(sshConfigHostId("Gate-1")).toBe(sshConfigHostId("gate-1"));
  expect(sshConfigHostId(" gate-1 ")).toBe(sshConfigHostId("gate-1"));
  expect(sshConfigHostId("gate-1")).not.toBe(sshConfigHostId("gate.1"));
});

describe("a route learned for a Host saved before Dure kept one", () => {
  const learned = {
    sshConfigAlias: "db",
    host: "10.0.0.5",
    port: 22,
    user: "ops",
    knownHostsName: "db-trust",
    routeDigest: "route.files",
  };
  const saved: SshHostConfig = {
    id: "host-1",
    name: "db",
    sshConfigAlias: " db ",
    followsSshConfig: true,
    knownHostsName: "db-trust",
    host: "10.0.0.5",
    port: 22,
    user: "ops",
    auth: "key",
  };

  it("reads only the backend's word", () => {
    expect(readLearnedSshRoute(learned)).toEqual(learned);
    expect(readLearnedSshRoute({ ...learned, knownHostsName: null })).toEqual({
      ...learned,
      knownHostsName: null,
    });
    for (const other of [
      null,
      { ...learned, routeDigest: "" },
      { ...learned, port: "22" },
      { ...learned, knownHostsName: "" },
      { ...learned, extra: true },
    ]) {
      expect(readLearnedSshRoute(other)).toBeUndefined();
    }
  });

  it("is about the Host that follows the alias where it led, and has no route yet", () => {
    expect(learnsSshRoute(saved, learned)).toBe(true);
    for (const other of [
      { ...saved, routeDigest: "saved.route" },
      { ...saved, followsSshConfig: undefined },
      { ...saved, sshConfigAlias: "db2" },
      { ...saved, host: "10.0.0.9" },
      { ...saved, port: 2222 },
      { ...saved, user: "root" },
      { ...saved, knownHostsName: "db-other" },
      { ...saved, knownHostsName: undefined },
    ]) {
      expect(learnsSshRoute(other, learned)).toBe(false);
    }
  });

  it("travels with every request and tells two places apart", () => {
    expect(sshConfigRoute({ ...saved, routeDigest: "route.files" })).toEqual({
      sshConfigAlias: "db",
      knownHostsName: "db-trust",
      routeDigest: "route.files",
    });
    const place = { host: "10.0.0.5", port: 22, user: "ops", knownHostsName: "db" };
    expect(sameSshHostPlace({ ...place, routeDigest: "a.b" }, { ...place, routeDigest: "a.b" })).toBe(true);
    expect(sameSshHostPlace({ ...place, routeDigest: "a.b" }, { ...place, routeDigest: "c.d" })).toBe(false);
  });
});
