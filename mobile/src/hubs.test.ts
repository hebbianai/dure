import { describe, expect, it } from "vitest";
import {
  forgetQuestion,
  hubListLabel,
  hubListing,
  hubReach,
  hubTitle,
  lastHubFailure,
  placeLine,
  shownEndpoint,
  sortHubs,
  unreadHubs,
} from "./hubs";
import type { HubProbe, HubRow } from "./ipc";
import { t } from "./i18n";
import type { PersonalWire } from "./personalCommands";

function hub(overrides: Partial<HubRow> = {}): HubRow {
  return {
    id: "SHA256:aaa",
    box_label: "맥북",
    endpoint: "192.168.0.12:47821",
    relay_offered: true,
    ...overrides,
  };
}

describe("hubTitle", () => {
  it("라벨을 쓴다", () => {
    expect(hubTitle(hub({ box_label: "맥북" }))).toBe("맥북");
  });

  /**
   * 지문으로 떨어지지 않는 것이 요점이다. `SHA256:…`는 사람이 자기 노트북을
   * 알아보는 데 쓸 수 없는 값이라, 그 줄은 목록에서 정체불명의 항목이 된다.
   */
  it("라벨이 비면 지문이 아니라 주소로 부른다", () => {
    const title = hubTitle(hub({ box_label: "   ", endpoint: "192.168.0.12:47821" }));
    expect(title).toBe("192.168.0.12:47821");
    expect(title).not.toContain("SHA256");
  });
});

describe("sortHubs", () => {
  it("uses the native server label order for computers with mixed scripts and case", () => {
    const names = ["여행", "studio", "Studio", "MacBook Pro"];
    expect(sortHubs(names.map(box_label => hub({ box_label }))).map(row => row.box_label))
      .toEqual(["MacBook Pro", "Studio", "studio", "여행"]);
  });

  it("이름순으로 정렬한다", () => {
    const sorted = sortHubs([hub({ box_label: "서버" }), hub({ box_label: "맥북" })]);
    expect(sorted.map((row) => row.box_label)).toEqual(["맥북", "서버"]);
  });

  /**
   * 같은 이름 둘이 화면을 다시 그릴 때마다 자리를 바꾸면, 사용자는 방금 본 줄을
   * 다시 찾아야 한다. 공장 기본 호스트명은 실제로 겹친다.
   */
  it("이름이 같으면 id로 순서를 확정한다", () => {
    const order = sortHubs([
      hub({ id: "SHA256:bbb", box_label: "맥북" }),
      hub({ id: "SHA256:aaa", box_label: "맥북" }),
    ]).map((row) => row.id);
    expect(order).toEqual(["SHA256:aaa", "SHA256:bbb"]);
  });
});

describe("unreadHubs", () => {
  const hubs = [
    hub({ id: "SHA256:c", box_label: "studio" }),
    hub({ id: "SHA256:b", box_label: "lab" }),
    hub({ id: "SHA256:a", box_label: "answered" }),
  ];
  const answered = { "SHA256:a": { sessions: [] } };

  it("names the paired computers that have not listed their sessions yet", () => {
    expect(unreadHubs(hubs, answered, {})).toEqual({ awaiting: ["lab", "studio"], lost: false, outdated: [] });
    expect(unreadHubs([], {}, {})).toEqual({ awaiting: [], lost: false, outdated: [] });
  });

  /** Waiting for one of these would promise an answer that never comes. */
  it("does not wait for a computer that has to be paired again", () => {
    for (const code of ["hub_not_this_machine", "hub_relay_required", "hub_unusable_pin"]) {
      expect(unreadHubs(hubs, answered, { "SHA256:b": code })).toEqual({
        awaiting: ["studio"],
        lost: true,
        outdated: [],
      });
    }
    expect(unreadHubs(hubs, answered, { "SHA256:b": "hub_computer_offline" }).lost).toBe(false);
    // What it once answered still stands.
    expect(unreadHubs(hubs, answered, { "SHA256:a": "hub_not_this_machine" }).lost).toBe(false);
  });

  /**
   * Its list is in a newer format than this phone reads: only an update ends
   * that, so Home names it in the update line, never in Waiting for, and not as
   * one to pair again. One that listed before stays listed as it was.
   */
  it("names a computer this version can't read for the update line instead", () => {
    const outdated = { "SHA256:b": "hub_phone_outdated", "SHA256:a": "hub_phone_outdated" };

    expect(unreadHubs(hubs, answered, outdated)).toEqual({
      awaiting: ["studio"],
      lost: false,
      outdated: [
        { hubId: "SHA256:a", hubLabel: "answered" },
        { hubId: "SHA256:b", hubLabel: "lab" },
      ],
    });
  });
});

describe("lastHubFailure", () => {
  /** A read that never reached the computer says nothing new about its list. */
  it("keeps a list this version can't read until the computer lists or answers otherwise", () => {
    for (const unreached of ["hub_unreachable", "hub_computer_offline"]) {
      expect(lastHubFailure("hub_phone_outdated", unreached)).toBe("hub_phone_outdated");
      expect(lastHubFailure(undefined, unreached)).toBe(unreached);
    }
    expect(lastHubFailure("hub_phone_outdated", "")).toBe("");
    expect(lastHubFailure("hub_phone_outdated", "hub_not_this_machine")).toBe("hub_not_this_machine");
    expect(lastHubFailure("hub_unreachable", "hub_phone_outdated")).toBe("hub_phone_outdated");
  });
});

describe("hubReach", () => {
  it("릴레이가 있으면 밖에서도 된다고 말한다", () => {
    expect(hubReach(hub({ relay_offered: true }))).toBe("밖에서도 연결됩니다");
  });

  it("릴레이가 없으면 재페어링이 필요하다고 말한다", () => {
    expect(hubReach(hub({ relay_offered: false }))).toBe(
      "인터넷 릴레이가 없습니다 · 다시 페어링하세요",
    );
  });
});

describe("shownEndpoint", () => {
  /** Phones dial a relay computer only through the relay, and a computer whose
   *  backend hosts the hub names port 0 (#1246). */
  it("leaves the address out for a computer reached through the relay", () => {
    expect(shownEndpoint(hub({ endpoint: "192.168.0.12:0", relay_offered: true }))).toBeUndefined();
    expect(shownEndpoint(hub({ relay_offered: true }))).toBeUndefined();
  });

  it("keeps it for a computer without a relay, the one that needs pairing again", () => {
    expect(shownEndpoint(hub({ relay_offered: false }))).toBe("192.168.0.12:47821");
  });
});

describe("placeLine", () => {
  it("is the reach alone without an address", () => {
    expect(placeLine(undefined, "밖에서도 연결됩니다")).toBe("밖에서도 연결됩니다");
    expect(placeLine("192.168.0.12:47821", "다시 페어링하세요")).toBe(
      "192.168.0.12:47821 · 다시 페어링하세요",
    );
  });
});

describe("hubListing", () => {
  const probe = (overrides: Partial<HubProbe & PersonalWire> = {}): HubProbe & PersonalWire => ({
    id: "SHA256:aaa",
    box_label: "맥북",
    device_label: "내 폰",
    relay_offered: true,
    sessions: [],
    layout: null,
    layout_note: null,
    direct_pairing: null,
    direct_pairing_error: null,
    unreachable: [],
    ...overrides,
  });

  it("keeps what home lists of a computer that answered, under the name the person paired", () => {
    expect(hubListing(hub({ box_label: "  " }), probe())).toEqual({
      hubId: "SHA256:aaa",
      hubLabel: "192.168.0.12:47821",
      reachable: true,
      sessions: [],
    });
  });

  /** By these the Host's own hub's rows are listed once (#2247). */
  it("keeps the account the computer reached each box as", () => {
    const boxes = [{ box_id: "ssh:build", user: "dev", host_key_fingerprints: ["SHA256:key"] }];
    expect(hubListing(hub(), probe({ boxes })).boxes).toEqual(boxes);
  });

  it("keeps whether the computer serves what its agents say to the person", () => {
    expect(hubListing(hub(), probe({ personal: true })).personal).toBe(true);
    expect(hubListing(hub(), probe())).not.toHaveProperty("personal");
  });

  it("offers message search only for a readable personal workspace that advertises it", () => {
    expect(hubListing(hub(), probe({ personal: true, personal_search_v1: true })).personalSearchV1).toBe(true);
    expect(hubListing(hub(), probe({ personal: true }))).not.toHaveProperty("personalSearchV1");
    expect(hubListing(hub(), probe({ personal_search_v1: true }))).not.toHaveProperty("personalSearchV1");
  });

  it("keeps whether the computer takes what the person chose or filled in for a question", () => {
    expect(hubListing(hub(), probe({ personal: true, personal_answers: true })).personalAnswers).toBe(true);
    expect(hubListing(hub(), probe({ personal: true }))).not.toHaveProperty("personalAnswers");
  });

  it("keeps the secret offer only while the hub says it serves it", () => {
    expect(hubListing(hub(), probe({ personal: true, secret_until_v1: true }))).not.toHaveProperty("secretUntilV1");
    expect(hubListing(hub(), probe({ personal: true, secret_v1: true, secret_until_v1: true })).secretUntilV1).toBe(true);
    expect(hubListing(hub(), probe({ personal: true, secret_v1: true })).secretV1).toBe(true);
    expect(hubListing(hub(), probe({ personal: true, personal_answers: true }))).not.toHaveProperty("secretV1");
    expect(hubListing(hub(), probe({ personal: true, messages_replace_v1: true })).messagesReplaceV1).toBe(true);
    expect(hubListing(hub(), probe({ personal: true }))).not.toHaveProperty("messagesReplaceV1");
  });

  it("keeps the newest phone feature the computer serves when this phone shows less", () => {
    expect(hubListing(hub(), probe({ newer_phone_feature: 2 })).newerPhoneFeature).toBe(2);
  });
});

/** A full Host's own hub is listed, and forgotten, by the account the phone
 *  reaches there (#2247); a computer as before. */
describe("a full Host's own hub in the list of computers", () => {
  const computer: HubRow = { id: "SHA256:laptop", box_label: "Laptop", endpoint: "a:0", relay_offered: true };
  const host: HubRow = {
    ...computer,
    id: "SHA256:host",
    box_label: "Build box",
    account: { user: "dev", host_key_fingerprints: ["SHA256:key"] },
  };

  it("is named by its account on the Host", () => {
    expect(hubListLabel(computer)).toBe("Laptop");
    expect(hubListLabel(host)).toBe(t("pairing.confirm.account", { user: "dev", host: "Build box" }));
  });

  it("is forgotten as a server, which keeps this phone on its own list", () => {
    expect(forgetQuestion(host)).toEqual({
      title: "computers.forgetHost.title",
      description: "computers.forgetHost.description",
      values: { server: hubListLabel(host) },
    });
    expect(forgetQuestion(computer).values).toEqual({ computer: "Laptop" });
  });
});
