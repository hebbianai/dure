import { describe, expect, it } from "vitest";
import {
  mainViewOf,
  normalizeSidebarTab,
  showsSpaceTabs,
  shownMainView,
} from "@/lib/sidebar/sidebarTabs";

describe("normalizeSidebarTab", () => {
  it("keeps supported tabs", () => {
    expect(normalizeSidebarTab("work")).toBe("work");
    expect(normalizeSidebarTab("files")).toBe("files");
    expect(normalizeSidebarTab("github")).toBe("github");
    expect(normalizeSidebarTab("plugin")).toBe("plugin");
    expect(normalizeSidebarTab("automations")).toBe("automations");
  });

  it("moves retired ssh, recovery, and extension tabs to spaces (#4620)", () => {
    expect(normalizeSidebarTab("ssh")).toBe("spaces");
    expect(normalizeSidebarTab("recovery")).toBe("spaces");
    expect(normalizeSidebarTab("extension")).toBe("spaces");
  });

  it("moves removed overview, agents, conversations, and search tabs to spaces", () => {
    expect(normalizeSidebarTab("overview")).toBe("spaces");
    expect(normalizeSidebarTab("agents")).toBe("spaces");
    expect(normalizeSidebarTab("conversations")).toBe("spaces");
    expect(normalizeSidebarTab("interactions")).toBe("spaces");
    expect(normalizeSidebarTab("search")).toBe("spaces");
  });

  // 시안 판을 띄워 두고 있던 사람이 업데이트 후 빈 사이드바에 갇히지 않아야
  // 한다 — 레일에서 탭이 사라졌으므로 되돌아갈 아이콘도 없다.
  it("moves the removed spacesRedesign tab to spaces", () => {
    expect(normalizeSidebarTab("spacesRedesign")).toBe("spaces");
  });

  // A window saved with Dure Tag's pane open (#2969) opens on Spaces.
  it("moves the removed Dure Tag tab to spaces", () => {
    expect(normalizeSidebarTab("tag")).toBe("spaces");
  });

  it("uses spaces for missing or unknown persisted values", () => {
    expect(normalizeSidebarTab(undefined)).toBe("spaces");
    expect(normalizeSidebarTab("unknown")).toBe("spaces");
  });
});

describe("mainViewOf", () => {
  it("shows Work for the Work tab, Channels for the Channels tab and the Spaces deck for every other tab", () => {
    expect(mainViewOf("work")).toBe("work");
    expect(mainViewOf("channels")).toBe("channels");
    for (const tab of ["spaces", "files", "github", "plugin", "automations"] as const) {
      expect(mainViewOf(tab)).toBe("spaces");
    }
  });
});

describe("shownMainView", () => {
  it("shows Channels only while the team space shows, and the deck in its place otherwise", () => {
    expect(shownMainView("channels", true)).toBe("channels");
    expect(shownMainView("channels", false)).toBe("spaces");
  });

  it("leaves Work and the deck as they are", () => {
    for (const channelsShown of [true, false]) {
      expect(shownMainView("work", channelsShown)).toBe("work");
      expect(shownMainView("spaces", channelsShown)).toBe("spaces");
    }
  });
});

describe("showsSpaceTabs", () => {
  it("shows the Space tabs only while a Space is on screen", () => {
    expect(showsSpaceTabs("spaces")).toBe(true);
    expect(showsSpaceTabs("work")).toBe(false);
    expect(showsSpaceTabs("channels")).toBe(false);
  });

  it("shows them under every sidebar tab that keeps the deck in front", () => {
    for (const tab of ["spaces", "files", "github", "plugin", "automations"] as const) {
      expect(showsSpaceTabs(shownMainView(mainViewOf(tab), true))).toBe(true);
    }
    expect(showsSpaceTabs(shownMainView(mainViewOf("work"), true))).toBe(false);
    expect(showsSpaceTabs(shownMainView(mainViewOf("channels"), true))).toBe(false);
    expect(showsSpaceTabs(shownMainView(mainViewOf("channels"), false))).toBe(true);
  });
});
