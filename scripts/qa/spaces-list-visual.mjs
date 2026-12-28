import assert from "node:assert/strict";

// Seed the saved layouts, attention and restore records of background Spaces.
async function seed(lang) {
  const { ensureLangLoaded } = await import("/src/lib/i18n.ts");
  const { useAgentAttention } = await import(
    "/src/lib/agents/agentAttentionStore.ts"
  );
  const { useHiddenFilePanes } = await import(
    "/src/lib/workspace/pane/hiddenFilePanesStore.ts"
  );
  const { usePaneTitleOverrides } = await import(
    "/src/lib/workspace/pane/paneTitleOverrideStore.ts"
  );
  const { useSpacesCollapsedGroups } = await import(
    "/src/lib/spaces/spacesCollapsedGroupsStore.ts"
  );
  const { HMUX_LOCAL_SHELL_WORKSPACE_ID } = await import(
    "/src/lib/hmux/identity/hmuxProviderSessionSource.ts"
  );
  await ensureLangLoaded(lang);
  const ko = lang === "ko";
  const store = window.__DURE_STORE__;
  const project = {
    id: "web",
    kind: "local",
    name: "storefront",
    path: "/work/storefront",
    isRepo: true,
  };
  const remote = {
    id: "service",
    kind: "ssh",
    sshHostId: "build",
    name: "payments",
    path: "/srv/payments",
    isRepo: true,
  };
  const agent = (id, displayName, branch, repo = project) => ({
    id,
    name: id,
    displayName,
    provider: id === "review" ? "claude" : "codex",
    projectId: repo.id,
    worktreePath: repo.path,
    branch,
    started: true,
    sessionId: "session-" + id,
    sessionKind: repo.kind === "ssh" ? "ssh" : "pty",
  });
  const agents = [
    agent("cart", ko ? "장바구니 수정" : "Fix cart totals", "fix/cart"),
    agent("review", ko ? "결제 화면 검토" : "Review checkout", "ui/checkout"),
    agent(
      "tests",
      ko ? "통합 테스트" : "Integration tests",
      "ci/payments",
      remote,
    ),
    agent("receipts", ko ? "영수증 정리" : "Update receipts", "receipts"),
  ];
  const panel = (contentComponent, title, params) => ({
    contentComponent,
    title,
    params,
  });
  const managed = (a) =>
    panel("agent", a.displayName, { agentRef: { agentId: a.id } });
  const binding = {
    schemaVersion: 1,
    runtime: "hmux_managed_v1",
    source: "local",
    hostId: "local",
    sessionId: "server",
    workspaceId: HMUX_LOCAL_SHELL_WORKSPACE_ID,
  };
  const layout = (panels) => ({
    // Dockview also needs the id on each panel when a language switch remounts it.
    panels: Object.fromEntries(
      Object.entries(panels).map(([id, definition]) => [id, { id, ...definition }]),
    ),
    grid: {
      width: 1080,
      height: 800,
      orientation: "HORIZONTAL",
      root: {
        type: "branch",
        size: 800,
        data: Object.keys(panels).map((id, index) => ({
          type: "leaf",
          size: 240,
          data: { id: String(index + 1), views: [id], activeView: id },
        })),
      },
    },
  });
  const spaces = [
    { id: "desk-shop", name: ko ? "스토어" : "Storefront" },
    { id: "desk-release", name: ko ? "배포" : "Release" },
    { id: "desk-empty", name: ko ? "아이디어" : "Ideas" },
  ];
  const server = ko ? "개발 서버 · 3000" : "Dev server · 3000";
  usePaneTitleOverrides.getState().setOverride("server", server, project.name);
  useHiddenFilePanes.getState().markHidden("notes", {
    desktopId: "desk-release",
    at: Date.now(),
    file: { source: "local", path: "/work/release/notes.md" },
  });
  useSpacesCollapsedGroups.setState({ collapsed: {} });
  store.setState({
    language: lang,
    spaces,
    activeSpaceId: "desk-empty",
    projects: [project, remote],
    agents,
    pinnedProjects: [],
    pinnedPanes: { "desk-release:plan": true },
    sshHosts: [
      {
        id: "build",
        name: "build-box",
        host: "build-box.example",
        user: "demo",
        port: 22,
        auth: "auto",
      },
    ],
    layouts: {
      "desk-shop": layout({
        cart: managed(agents[0]),
        review: managed(agents[1]),
        server: panel("terminal", server, {
          sessionId: "server",
          binding,
          cwd: project.path,
          branch: "main",
        }),
        editor: panel("fileviewer", "checkout.tsx", {
          path: project.path + "/src/checkout.tsx",
          source: "local",
        }),
        preview: panel("browser", ko ? "스토어 미리보기" : "Preview shop", {
          url: "http://localhost:3000",
        }),
      }),
      "desk-release": layout({
        tests: managed(agents[2]),
        git: panel("git", ko ? "변경 사항" : "Changes", {
          projectId: remote.id,
          branch: "main",
        }),
        plan: panel("fileviewer", "release.md", {
          source: "local",
          path: "/work/release/release.md",
        }),
      }),
      "desk-empty": layout({}),
    },
    agentActivity: { cart: "working", review: "input", tests: "waiting" },
  });
  useAgentAttention.setState({
    displayStates: { cart: "working", review: "input", tests: "waiting" },
  });
}

async function sizeList({ width, theme }) {
  const { useWindowSidebarStore } = await import(
    "/src/lib/sidebar/windowSidebarStore.ts"
  );
  const { SIDEBAR_RAIL_WIDTH } = await import(
    "/src/lib/sidebar/windowSidebarState.ts"
  );
  window.__DURE_STORE__.getState().setUiPrefs({ theme });
  useWindowSidebarStore.getState().setWidth(width + SIDEBAR_RAIL_WIDTH);
}

export async function captureSpacesList(page, capture) {
  const row = (id) => page.locator('[data-space-key="' + id + '"]');
  const selected = page.locator("[data-space-selected]");
  const menu = page.locator('[data-slot="context-menu-content"]');
  const settle = async () =>
    page.evaluate(async () => {
      await document.fonts.ready;
      await new Promise((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
      );
    });
  const toggleMixed = async () => {
    for (const id of ["review", "server", "editor"]) {
      await row(id)
        .getByRole("button")
        .first()
        .click({ modifiers: ["Control"] });
    }
  };
  for (const lang of ["en", "ko"]) {
    await page.evaluate(seed, lang);
    await page.waitForFunction(
      (lang) =>
        document.documentElement.lang === lang &&
        document.querySelectorAll("[data-space-key]").length === 9,
      lang,
    );
    for (const theme of ["light", "dark"]) {
      for (const width of [300, 200]) {
        const name = ["spaces", lang, theme, width].join("-");
        await page.mouse.move(1150, 750);
        await page.evaluate(sizeList, { width, theme });
        await page.waitForFunction(
          ({ width, theme }) =>
            document.querySelector("[data-spaces-list]")?.clientWidth ===
              width &&
            document.documentElement.classList.contains("dark") ===
              (theme === "dark"),
          { width, theme },
        );
        await settle();
        const facts = await page.evaluate(() => {
          const list = document.querySelector("[data-spaces-list]");
          const rows = [...list.querySelectorAll("[data-space-key]")];
          const search = document.querySelector('input[role="searchbox"]');
          const style = getComputedStyle(search);
          const pen = document.createElement("canvas").getContext("2d");
          pen.font = style.font;
          // Some Chromium versions leave an input's padding out of clientWidth.
          const width =
            search.getBoundingClientRect().width -
            parseFloat(style.borderLeftWidth) -
            parseFloat(style.borderRightWidth) -
            parseFloat(style.paddingLeft) -
            parseFloat(style.paddingRight);
          return {
            right: Math.ceil(list.getBoundingClientRect().right),
            leadingSeparators: [
              ...list.querySelectorAll('[data-slot="space-row-info"]'),
            ]
              .filter((group) => {
                const lineStarts = new Set();
                return [...group.children].some((field) => {
                  const bounds = field.getBoundingClientRect();
                  if (lineStarts.has(bounds.top)) return false;
                  lineStarts.add(bounds.top);
                  const gutter = parseFloat(
                    getComputedStyle(field).paddingLeft,
                  );
                  return (
                    bounds.left + gutter >
                    group.parentElement.getBoundingClientRect().left + 0.5
                  );
                });
              })
              .map((group) => group.innerText),
            keys: rows.map((r) => r.dataset.spaceKey),
            overflow: rows
              .filter((r) => r.scrollWidth > r.clientWidth)
              .map((r) => r.dataset.spaceKey),
            tones: rows
              .slice(0, 2)
              .map(
                (r) => r.querySelector("[data-agent-tone]")?.dataset.agentTone,
              ),
            placeholder: search.placeholder,
            needs: pen.measureText(search.placeholder).width,
            has: width,
            count: list.querySelectorAll("[data-space-desktop-section]").length,
            showsAgentWithoutPane: /Update receipts|영수증 정리/.test(list.innerText),
          };
        });
        assert.equal(facts.count, 3);
        assert.deepEqual(facts.keys, [
          "cart",
          "review",
          "server",
          "editor",
          "preview",
          "plan",
          "tests",
          "git",
          "notes",
        ]);
        assert.deepEqual(facts.overflow, []);
        assert.deepEqual(facts.leadingSeparators, []);
        assert.deepEqual(facts.tones, ["live", "attention"]);
        assert.equal(facts.showsAgentWithoutPane, false);
        assert.equal(
          facts.placeholder,
          lang === "en" ? "Search panes" : "pane 검색",
        );
        assert.ok(
          facts.needs <= facts.has,
          `Search placeholder must fit: ${name} needs ${facts.needs}, has ${facts.has}`,
        );
        assert.match(await row("tests").innerText(), /build-box/);
        const clip = {
          x: 0,
          y: 0,
          width: facts.right,
          height: page.viewportSize().height,
        };
        await capture(name, clip);
        for (const [kind, id] of [
          ["agent", "review"],
          ["terminal", "server"],
          ["mixed", "server"],
        ]) {
          if (kind === "mixed") await toggleMixed();
          assert.equal(await selected.count(), kind === "mixed" ? 3 : 0);
          await row(id).click({
            button: "right",
            position: { x: width - 28, y: 19 },
          });
          await menu.waitFor();
          await settle();
          const text = await menu.innerText();
          if (kind === "agent") {
            assert.equal(await menu.getByRole("menuitem").count(), 2);
            assert.match(text, /Close pane|pane 닫기/);
          } else if (kind === "terminal")
            assert.match(text, /End terminal|터미널 종료/);
          else
            assert.match(text, /Close 3 panes|pane 3개 닫기/);
          const box = await menu.boundingBox();
          await capture(name + "-" + kind, {
            ...clip,
            width: Math.ceil(box.x + box.width + 24),
          });
          if (kind === "agent") {
            await page.keyboard.press("Escape");
            await menu.waitFor({ state: "hidden" });
          } else {
            // The question, whose button repeats the menu's words.
            await menu.getByRole("menuitem").last().click();
            await menu.waitFor({ state: "hidden" });
            await settle();
            await capture(name + "-" + kind + "-question", clip);
            await page
              .getByRole("button", { name: /^(Cancel|취소)$/ })
              .click();
          }
          if (kind === "mixed") await toggleMixed();
        }
      }
    }
  }
}
