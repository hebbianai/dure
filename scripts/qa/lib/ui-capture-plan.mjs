// What `pnpm ui:capture` renders and where it writes, kept apart from the
// browser and git work in ../ui-capture.mjs.

export const UI_CAPTURE_THEMES = Object.freeze(["light", "dark"]);

/** Branches the merge-base for `--before` is taken with, first that exists:
 * a fork's clone names the project's repository `upstream`. */
export const UI_CAPTURE_BASE_BRANCHES = Object.freeze(["upstream/main", "origin/main", "main"]);

const schedulePauses = {
  page: "scripts/qa/schedule-workspace.fixture.html",
  scenes: ["schedules", "schedules-ko", "runs", "runs-ko"],
  about: "Automatic and manual pauses, an active schedule and three runs with different blockers",
};

const workCorner = {
  page: "scripts/qa/work-goes-on.fixture.html",
  scenes: ["limit-corner"],
  about: "A folder question in the corner above a Work conversation's last message and account switch",
};

const customApps = {
  page: "scripts/qa/mail.fixture.html",
  scenes: ["custom-preview", "custom-granted", "custom-rule", "custom-refused", "custom-signin-host"].flatMap((scene) => [scene, `${scene}-ko`]),
  about: "Settings › Apps with an MCP host preview, project access and rule removal, a registration refusal and a separate sign-in host prompt",
};

const serverApps = {
  page: "scripts/qa/mail.fixture.html",
  scenes: ["server-grant", "server-used", "server-key-changed", "write-server", "write-server-list", "write-server-list-open", "write-server-disconnected", "write-server-uncertain"]
    .flatMap((scene) => [scene, scene + "-ko"]),
  about: "Apps access for one project on a server, its last use and a one-time decision in Work",
};

const appWrites = {
  page: "scripts/qa/mail.fixture.html",
  scenes: ["write-waiting", "write-tool-changed", "write-saved", "write-unsaved", "write-automatic", "write-automatic-refused", "write-automatic-uncertain", "write-allowed", "write-denied", "write-withdrawn", "write-reconnect", "write-refused", "write-uncertain", "write-repeat", "custom-granted"]
    .flatMap((scene) => [scene, scene + "-ko"]),
  about: "Work decisions and automatic app calls, including changed tools, failed saves and a second request after an uncertain result",
};

const accountsSetup = {
  page: "scripts/qa/accounts-setup.fixture.html",
  about: "Antigravity accounts with setup pending, complete and signed out",
};

const chatContext = {
  page: "scripts/qa/chat-next-turn-settings.fixture.html",
  scenes: ["context-none", "context-12", "context-62", "context-85", "context-100", "context-tooltip"],
  about: "Chat composer with conversation context usage and its tooltip",
};

const chatWake = {
  page: "scripts/qa/chat-next-turn-settings.fixture.html",
  scenes: ["held", "continued", "continued-unsent"],
  about: "A Chat waiting for another Agent and one continued in that Agent",
};

const chatQueue = {
  page: "scripts/qa/chat-next-turn-settings.fixture.html",
  scenes: ["queue-3", "queue-12", "queue-12-open", "queue-120-open", "queue-notice"],
  about: "A conversation and its composer with three messages, a closed or open queue, a long queue and a notice",
};

const agentKeptMessages = {
  page: "scripts/qa/agent-kept-messages.fixture.html",
  about: "The line above a terminal agent's message box about messages behind a handover: how many wait, during it and after, one that may not have arrived, and those for another conversation",
};

const restingTerminal = {
  page: "scripts/qa/native-conversation-launch.fixture.html",
  scenes: ["work-resting-short", "work-resting-long", "work-resting-short-ko", "work-resting-long-ko"],
};

const agentUpdate = {
  page: "scripts/qa/native-conversation-launch.fixture.html",
  scenes: ["large-update-en", "large-update-ko"],
};

const agentUpdateProgress = {
  page: "scripts/qa/native-conversation-launch.fixture.html",
  scenes: ["update-running-en", "update-stopped-en", "update-running-ko", "update-stopped-ko"],
};

const markdownSvg = {
  page: "scripts/qa/markdown-svg.fixture.html",
  scenes: ["picture", "source", "wide", "tall"],
};

const backendCommands = {
  page: "scripts/qa/backend-host-setup.fixture.html",
  scenes: ["en", "ko"].flatMap((lang) =>
    ["on", "off", "shared", "shared-off", "paired", "absent"].map((state) => `commands-${lang}-${state}`)),
};

const launchAccount = {
  page: "scripts/qa/first-start.fixture.html",
  scenes: ["account-first", "account-first-ko", "account-switched", "account-picked", "account-full",
    "account-default-switched", "account-default-picked", "account-cloud"],
};

const cloudStepScenes = ["waiting", "other", "sent"]
  .flatMap((state) => ["", "-ko"].map((lang) => `cloud_environment_unavailable-${state}-narrow${lang}`))
const startPlaceScenes = ["cloud", "unpushed", "files", "picked", "setup", "unused", "busy", "also", "kept"]
  .flatMap((why) => [`place-${why}`, `place-${why}-ko`]);

const paneHealthHover = {
  page: "scripts/qa/pane-health-hover.fixture.html",
  scenes: ["", "-ko"].flatMap((lang) =>
    ["stopped-known", "stopped-unknown", "error-known", "error-unknown", "recovering-known", "stopped-nothing"].map(
      (scene) => `${scene}${lang}`,
    )),
};

const projectReaders = {
  page: "scripts/qa/project-readers.fixture.html",
  scenes: ["settings", "team", "files", "long", "reason", "moved", "refused", "read-only", "list"]
    .flatMap((scene) => ["en", "ko"].map((lang) => scene + "-" + lang)),
  about: "Project readers in Settings, Team reviews, waiting conversations and review cards with answers or links to the reader and Settings",
};

const projectAccounts = {
  page: "scripts/qa/project-accounts.fixture.html",
  scenes: ["settings", "editor", "other-app", "read-only", "confirm", "status", "keep-row", "keep-picker", "keep-warning", "keep-move"]
    .flatMap((scene) => ["en", "ko"].map((lang) => `${scene}-${lang}`)),
  about: "Accounts for each project in Settings, in-place editor warnings, manual-move confirmations, and recovery/schedule status lines",
};

const settingsStorage = {
  page: "scripts/qa/settings-storage.fixture.html",
  scenes: ["en", "ko", "fr"].flatMap((lang) =>
    ["rows", "confirm-one", "confirm-many", "result", "auto-remove-offer", "auto-remove-on"].map(
      (state) => `${state}-${lang}`,
    ),
  ),
};

/**
 * The pages a capture can show. `app` is the whole app over the canned
 * backend; the others are QA browser fixtures that render their components
 * without their driver's steps, at the size their driver uses. A new fixture
 * page becomes capturable with one entry here. A page that shows more than one
 * state by its `?scene=` names them in `scenes`; each is captured.
 */
export const UI_CAPTURE_FIXTURES = Object.freeze({
  app: {
    page: "index.html",
    viewport: { width: 1440, height: 900 },
    about: "The whole app, with no projects or agents yet",
  },
  "git-push": {
    page: "scripts/qa/git-push.fixture.html",
    viewport: { width: 760, height: 520 },
    scenes: ["public", "unknown", "unchecked", "unchecked-many", "internal", "force", "force-checking"].flatMap((state) => [state + "-en", state + "-ko"]),
    about: "Email address review before push and force push, and the notice after an internal push",
  },
  "phone-access": {
    page: "scripts/qa/phone-access.fixture.html",
    viewport: { width: 720, height: 900 },
    scenes: ["en", "ko"],
    about: "Settings → Phone, waiting for a key, earlier pairings, conflicts and per-server access",
  },
  "pane-restart": {
    page: "scripts/qa/one-interface.fixture.html",
    viewport: { width: 920, height: 800 },
    scenes: ["en", "ko"].flatMap((lang) =>
      ["rest", "working", "ssh", "turn", "background", "older", "terminal"].map((state) => "restart-" + state + "-" + lang)),
    about: "Restart choices in an agent or terminal pane",
  },
  "one-interface": {
    page: "scripts/qa/one-interface.fixture.html",
    viewport: { width: 1480, height: 940 },
    viewportForScene: (scene) => /^(menu|narrow)-/.test(scene) ? { width: 900, height: 600 } : undefined,
    scenes: ["en", "ko"].flatMap((lang) => [
      "toolbar", "narrow", "menu", "new", "other", "windows", "title", "more", "schedule",
      "environment", "terminal", "appearance", "general", "goal", "empty-goal", "goal-menu", "work-goal-menu",
    ].map((scene) => scene + "-" + lang)),
    about: "Agent and Work actions, launches, automations and settings",
  },
  ...Object.fromEntries([960, 360].map((width) => [`gemini-extension-${width}`, {
    page: "scripts/qa/gemini-extension.fixture.html",
    scenes: ["en", "ko"].flatMap((lang) =>
      ["local", "server", "terminal", "cancelled", "installed", "settings"].map((state) => `${state}-${lang}`)),
    viewport: { width, height: 640 },
    about: "Gemini extension on this computer and a server, its setup terminal, confirmation and Settings",
  }])),
  "shared-project": {
    page: "scripts/qa/shared-project.fixture.html",
    viewport: { width: 720, height: 480 },
    about: "Adding a Windows project folder other accounts can change",
  },
  "accounts-setup": {
    ...accountsSetup,
    scenes: ["en", "ko", "dialog", "keep", "keep-ko", "keep-menu", "keep-menu-ko"],
    viewport: { width: 720, height: 540 },
  },
  "accounts-setup-narrow": {
    ...accountsSetup,
    scenes: ["en", "ko", "fr"],
    viewport: { width: 320, height: 680 },
  },
  "usage-account-menu": {
    page: "scripts/qa/usage-account-menu.fixture.html",
    viewport: { width: 420, height: 640 },
    scenes: ["popover-en", "popover-ko", "open-en", "open-ko"],
    about: "Desktop title-bar provider usage popover and account menu with local scope note, same-email workspaces, active alias, unknown identity, full limit warning, Other logins heading and signed-out sign-in row",
  },
  "usage-account-menu-narrow": {
    page: "scripts/qa/usage-account-menu.fixture.html",
    viewport: { width: 320, height: 680 },
    scenes: ["open-en", "open-ko"],
    about: "Desktop title-bar provider usage account menu in a narrow layout",
  },
  mail: {
    page: "scripts/qa/mail.fixture.html",
    viewport: { width: 740, height: 600 },
    scenes: ["setup", "setup-ko", "accounts", "accounts-ko", "grant", "grant-ko", "disconnect", "disconnect-ko", "empty", "empty-ko", "recovery", "recovery-ko"],
    about: "Settings › Apps with personal mail setup, separate accounts, an expired sign-in and disconnect",
  },
  "apps-server": { ...serverApps, viewport: { width: 720, height: 480 },
    viewportForScene: (scene) => scene.includes("list-open") ? { width: 1000, height: 540 } : undefined },
  "apps-server-narrow": { ...serverApps, viewport: { width: 390, height: 540 },
    viewportForScene: (scene) => scene.includes("list-open") ? { width: 614, height: 540 } : undefined },
  "apps-write": { ...appWrites, viewport: { width: 720, height: 690 } },
  "apps-write-narrow": { ...appWrites, viewport: { width: 390, height: 750 } },
  "apps-custom": { ...customApps, viewport: { width: 740, height: 740 } },
  "apps-custom-narrow": { ...customApps, viewport: { width: 390, height: 880 } },
  "apps-narrow": {
    page: "scripts/qa/mail.fixture.html",
    viewport: { width: 390, height: 780 },
    scenes: ["connect", "tracker", "expired", "renewal"].flatMap((scene) => [scene, `${scene}-ko`]),
    about: "Settings › Apps with mail and an issue tracker before and after sign-in",
  },
  "kept-values": {
    page: "scripts/qa/kept-values.fixture.html",
    viewport: { width: 760, height: 760 },
    scenes: ["list", "list-ko", "left", "left-ko", "server-pending", "server-pending-ko", "forgotten", "forgotten-ko"],
    about: "Settings › Kept passwords and keys: two values, one that couldn't be removed, and after Forget",
  },
  "conversation-storage": {
    page: "scripts/qa/conversation-storage.fixture.html",
    viewport: { width: 760, height: 640 },
    scenes: ["empty", "few", "many", "stopped", "confirm", "removed", "many-ko", "confirm-ko"],
    about: "Settings › Storage › Agent conversations: empty, few, many projects with helpers and Other folders, stopped early, inline removal confirmation, post-removal summary, and Korean",
  },
  "markdown-svg": {
    ...markdownSvg,
    viewport: { width: 960, height: 840 },
    about: "Markdown file diagrams and their SVG source",
  },
  "markdown-svg-narrow": {
    ...markdownSvg,
    viewport: { width: 380, height: 840 },
    about: "Markdown file diagrams and their SVG source in a narrow pane",
  },
  "first-start": {
    page: "scripts/qa/first-start.fixture.html",
    viewport: { width: 1100, height: 800 },
    scenes: ["new", "reply", "phone", "empty", "minimum"],
    about: "First-start guidance and the empty New greeting, over read-only conversation fixtures",
  },
  "start-place": {
    page: "scripts/qa/first-start.fixture.html",
    viewport: { width: 440, height: 500 },
    scenes: startPlaceScenes,
    about: "Where Dure started an agent for the cloud if possible, and why, and the question whether a repository's tasks may use the cloud, in a narrow pane",
  },
  "launch-account": {
    ...launchAccount,
    viewport: { width: 1100, height: 660 },
    about: "The first message on the login used first, on another login at a limit, on a picked login or on a login with no alternative",
  },
  "launch-account-narrow": {
    ...launchAccount,
    viewport: { width: 380, height: 660 },
    about: "The same launch choices in a 380px Work pane",
  },
  "permission-words": {
    page: "scripts/qa/work-new.fixture.html",
    viewport: { width: 1060, height: 680 },
    scenes: ["settings-off", "settings-on", "permissions-goose", "permissions-claude", "permissions-oh-my-pi"],
    about: "Settings with Hermes bypass off and on beside Cline and Oh My Pi, and the permissions in Work New for Goose, Claude Code and Oh My Pi",
  },
  "work-new": {
    page: "scripts/qa/work-new.fixture.html",
    viewport: { width: 1100, height: 760 },
    scenes: ["cloud-one", "cloud-five", ...["en", "es", "fr", "ja", "ko", "pt", "zh"].map((lang) => `cloud-five-narrow-${lang}`),
      "empty", "project", "menu", "narrow", "name", "name-narrow", "limit", "failed", "cloud-refused", "cloud-refused-long-ko", "waits", "waits-narrow",
      "places-none", "places", "places-many", "branches", "branches-many", "chosen-branch-menu", "chosen-worktree-narrow", "chosen-branch-narrow", "chosen-worktree-narrow-ko", "chosen-branch-narrow-ko", "places-narrow-ko",
      "computers", "computers-ko", "computers-narrow", "computers-narrow-ko", "if-possible-narrow", "if-possible-narrow-ko",
      "always-off", "always-off-ko", "always-off-narrow", "always-off-narrow-ko", "always-on", "always-on-narrow-ko"],
    about: "Work New with the shared composer, its run menu, the places and branches a new agent can start from, a narrow pane, the agent's name being edited, the computers with the cloud if possible and always for a repository, a limited account, the question before sending task details to the cloud, a start that failed, and one that waits about its folder",
  },
  "work-new-server-permissions": {
    page: "scripts/qa/work-new.fixture.html",
    viewport: { width: 1100, height: 760 },
    scenes: ["server-fallback", "server-default-bypass", "server-override", "server-permissions-menu"],
    about: "Work New targeting a remote server backend: effective approval mode and origin in the run summary (fallback, saved bypass default, per-run override) and Permissions submenu",
  },
  "launch-menu": {
    page: "scripts/qa/launch-menu.fixture.html",
    viewport: { width: 900, height: 680 },
    scenes: ["hard", "auto", "medium", "named", "running", "overrides", "limit", "refusal", "missing-model", "settings", "settings-server", "settings-offline",
      "settings-waiting", "settings-unconfirmed", "settings-failed", "settings-both", "unavailable", "quota"]
      .flatMap((state) => [state, state + "-ko"]),
    about: "Launch choices in the composer and Settings, in English and Korean",
  },
  "agent-start-line": {
    page: "scripts/qa/agent-start-line.fixture.html",
    viewport: { width: 900, height: 360 },
    scenes: ["starting", "worktree", "first-chat", "server", "several", "list", "room", "changed", "changed-here", "changed-windows", "missing", "mode", "chat", "branch", "late"],
    about: "The line about an agent that New agent is starting, and the agent list beside it",
  },
  "pane-health-hover": {
    ...paneHealthHover,
    viewport: { width: 560, height: 380 },
    about: "The open hover of a pane's health chip: stopped answering, not connected or recovering, with a reason Dure knows, one it doesn't, or nothing known",
  },
  "pane-health-hover-narrow": {
    ...paneHealthHover,
    viewport: { width: 320, height: 380 },
    about: "The same hover in a 320px window",
  },
  "backend-commands": {
    ...backendCommands,
    viewport: { width: 1200, height: 900 },
    about: "Settings → Servers, messages from commands to the phone",
  },
  "backend-commands-narrow": {
    ...backendCommands,
    viewport: { width: 900, height: 900 },
    about: "Messages from commands at the main window's minimum width",
  },
  "backend-host-setup": {
    page: "scripts/qa/backend-host-setup.fixture.html",
    viewport: { width: 900, height: 1000 },
    about: "Settings → Backends with SSH Hosts; ?scene= opens Set up or Add Host",
  },
  "backend-setup-paused": {
    page: "scripts/qa/backend-host-setup.fixture.html",
    viewport: { width: 780, height: 560 },
    scenes: ["en", "ko"].flatMap((lang) =>
      ["one", "many"].map((state) => `setup-paused-${state}-${lang}`)),
    about: "Settings → Servers after setup finds schedules paused by a removal",
  },
  "backend-login-denied": {
    page: "scripts/qa/backend-host-setup.fixture.html",
    viewport: { width: 780, height: 560 },
    scenes: ["login-denied-en", "login-denied-ko"],
    about: "Settings → Servers with a backend whose server accepted none of this computer's SSH keys",
  },
  "backend-server-refused": {
    page: "scripts/qa/backend-host-setup.fixture.html",
    viewport: { width: 780, height: 700 },
    scenes: ["key", "file", "server", "saved"].flatMap((what) => ["en", "ko"].map((lang) => `refused-${what}-${lang}`)),
    about: "Settings → Servers when a server that is on refused: no key accepted, a key file others can open, another server key, and two rows",
  },
  "backend-remove-dialog": {
    page: "scripts/qa/backend-host-setup.fixture.html",
    viewport: { width: 720, height: 820 },
    scenes: ["en", "ko"].flatMap((lang) =>
      ["agents", "stopping", "partial", "paused"].map((state) => `remove-dialog-${state}-${lang}`)),
    about: "Remove backend while agents run there: the button that stops them, while it does, partly done, and the plan afterwards",
  },
  "chat-ended": {
    page: "scripts/qa/chat-ended.fixture.html",
    viewport: { width: 900, height: 460 },
    scenes: ["ended", "starting", "refused", "refused-narrow", "waits"],
    about: "A Chat that ended with a message written: before Send, starting for the message, refused by the backend, and with a queued message that waits on a Resume",
  },
  "chat-cloud": {
    page: "scripts/qa/chat-ended.fixture.html",
    viewport: { width: 900, height: 620 },
    scenes: ["cloud_sign_in", "cloud_sign_in-ko", "cloud_sign_in-narrow", "cloud_sign_in-narrow-ko", "cloud_environment_unavailable", "cloud_environment_unavailable-ko", "cloud_environment_unavailable-narrow", "cloud_environment_unavailable-narrow-ko", "cloud_environment_unavailable-later", ...cloudStepScenes, "cloud_turn_failed", "cloud_not_resumable", "cloud_cli_missing", "cloud_cli_old", "cloud_refused_followup", "cloud_lost", "cloud_lost-narrow", "cloud_lost-ko", "cloud_answered", "cloud_answered-ko", "cloud_unanswered"],
    about: "Codex Cloud turn failures with Dure's explanation below the reason, and the question for a step only the person can do, before and after Not now and while Dure waits for it",
  },
  "chat-cloud-result": {
    page: "scripts/qa/chat-ended.fixture.html",
    viewport: { width: 900, height: 620 },
    scenes: ["cloud_push_private", "cloud_push_private-narrow", "cloud_push_public", "cloud_push_public-narrow", "cloud_push_unknown", "cloud_push_unknown-narrow", "cloud_push_internal", "cloud_result_here", "cloud_result_here-narrow", "cloud_result_not_fetched", "cloud_result_different", "cloud_result_checked_out", "cloud_result_checked_out-narrow", "cloud_result_own_commits", "cloud_result_own_commits-narrow", "cloud_result_here_address", "cloud_result_here_address-ko", "cloud_result_here_address-narrow", "cloud_result_here_address-narrow-ko", "cloud_result_checked_out_addresses", "cloud_result_checked_out_addresses-narrow-ko"],
    about: "What Dure asked a cloud agent to do with its changes, and where they are: in the project, not fetched, not what the agent named, and beside a branch of the project's own, also with email addresses in its commits",
  },
  "chat-cloud-question": {
    page: "scripts/qa/chat-ended.fixture.html",
    viewport: { width: 900, height: 620 },
    scenes: ["cloud_question_public", "cloud_question_public-narrow", "cloud_question_public-ko", "cloud_question_public-narrow-ko", "cloud_question_unknown-narrow", "cloud_question_unknown-narrow-ko", "cloud_question_internal-narrow", "cloud_question_server", "cloud_question_long-narrow", "cloud_question_long-narrow-ko", "cloud_question_older", "cloud_push_allowed", "cloud_push_allowed-narrow", "cloud_push_allowed-narrow-ko", "cloud_allowed", "cloud_allowed-narrow", "cloud_allowed-ko", "cloud_allowed-narrow-ko", "cloud_uses", "cloud_uses-ko", "cloud_uses-narrow", "cloud_uses-narrow-ko"],
    about: "Whether to bring a cloud agent's changes here: the question, on a server, after a later turn, what Dure asks once the person said Always, those repositories in Settings, and the ones that use the cloud when possible",
  },
  "chat-cloud-private": {
    page: "scripts/qa/chat-ended.fixture.html",
    viewport: { width: 900, height: 480 },
    scenes: ["cloud_private", "cloud_private_all", "cloud_left_out"].flatMap((scene) =>
      ["", "-ko", "-narrow", "-narrow-ko"].map((variant) => scene + variant)),
    about: "A message the cloud was not given for a private detail, back in the composer with why and Send anyway, also with all five kinds, and one Dure delivered without two of its details, in Korean and in a narrow pane",
  },
  "chat-failed-turn": {
    page: "scripts/qa/chat-ended.fixture.html",
    viewport: { width: 900, height: 520 },
    scenes: ["failed_words", "failed_words-ko", "failed_words-narrow", "failed_words-narrow-ko", "failed_limit", "failed_limit-ko", "failed_limit-narrow", "failed_limit-narrow-ko", "failed_limit_moves", "failed_limit_moves-ko", "failed_limit_moves-narrow", "failed_limit_moves-narrow-ko", "failed_limit_both", "failed_limit_both-ko", "failed_limit_both-narrow", "failed_limit_both-narrow-ko", "failed_limit_moving", "failed_limit_other_login", "failed_limit_other_login-ko", "failed_limit_other_login-narrow", "failed_limit_other_login-narrow-ko", "failed_again", "failed_again-narrow", "failed_unconfirmed", "failed_unconfirmed-ko", "failed_unconfirmed-narrow", "failed_unconfirmed-narrow-ko", "failed_refused", "failed_deleted", "failed_deleted-ko", "failed_deleted-narrow", "failed_deleted-narrow-ko"],
    about: "A Chat whose latest turn failed, in one box with its ways on: with the provider's words, at a limit, at one where Claude Code may take over from Codex, at both providers' limits, and for a cause that may pass, in Korean and in a narrow pane; a start that nobody confirmed, beside one its host refused; and a turn that can't be tried again, since the message it held was deleted",
  },
  "chat-moved-to-claude": {
    page: "scripts/qa/chat-ended.fixture.html",
    viewport: { width: 900, height: 520 },
    scenes: ["moved_to_claude", "moved_to_claude-ko", "moved_to_claude-narrow", "moved_to_claude-narrow-ko"],
    about: "A Codex Chat that its person moved to Claude Code at its limit, with the offer to go on that way by itself, in Korean and in a narrow pane",
  },
  "chat-goes-on": {
    page: "scripts/qa/chat-ended.fixture.html",
    viewport: { width: 900, height: 420 },
    scenes: ["goes_on", "goes_on-narrow", "goes_on-ko", "goes_on-narrow-ko", "goes_on_unreached", "goes_on_soon", "goes_on_went", "failed_again"],
    about: "A Chat whose turn a passing fault cut off: the wait with its two choices, in Korean and in a narrow pane, while the provider can't be reached, before the wait is set, after it went on, and once Dure gave up",
  },
  "chat-queued-again": {
    page: "scripts/qa/chat-ended.fixture.html",
    viewport: { width: 900, height: 620 },
    scenes: ["unread", "given", "told", "both", "toldBoth", "stopped", "withdrawn", "withdrawn-narrow", "deleted", "deleted-ko", "deletedNotice"],
    about: "A Chat whose provider ended before it read a message: the message waiting again, the Chat once it ran it, a Chat that ran Dure's notice of the cut, which holds the message, a Chat that ran two messages of one cut turn, a Chat that ran Dure's notice of the cut of such a turn, which holds both, a Chat whose person had pressed Stop in that turn, a Chat whose notice of the cut Dure withdrew, also in a narrow pane, and a message its sender deleted while a turn held it: in a turn that ran, also in Korean, and in a cut turn whose notice went on without it",
  },
  "chat-context": { ...chatContext, viewport: { width: 760, height: 480 } },
  "chat-context-narrow": { ...chatContext, viewport: { width: 320, height: 480 } },
  "chat-wake": { ...chatWake, viewport: { width: 860, height: 360 } },
  "chat-wake-narrow": { ...chatWake, viewport: { width: 320, height: 400 } },
  "chat-queue": { ...chatQueue, viewport: { width: 760, height: 480 } },
  "chat-queue-narrow": { ...chatQueue, viewport: { width: 320, height: 400 } },
  "work-digest": {
    ...agentKeptMessages,
    viewport: { width: 760, height: 300 },
    scenes: ["digest", "digest-ko", "digest-narrow", "digest-narrow-ko"],
    about: "Work inbox digest count and deadline above the composer, wide and narrow in English and Korean",
  },
  "agent-kept-messages": {
    ...agentKeptMessages,
    viewport: { width: 760, height: 300 },
    scenes: ["writing", "waiting", "uncertain", "other", "failed", "long"],
  },
  "agent-kept-messages-narrow": {
    ...agentKeptMessages,
    viewport: { width: 380, height: 420 },
    scenes: ["en", "es", "fr", "ja", "ko", "pt", "zh"].flatMap((lang) =>
      ["writing", "uncertain", "other", "failed"].map((scene) => `${scene}-${lang}`)),
  },
  "chat-unconfirmed": {
    page: "scripts/qa/chat-ended.fixture.html",
    viewport: { width: 900, height: 620 },
    scenes: ["unconfirmed", "unconfirmed-ko", "unconfirmed-narrow", "unconfirmed-narrow-ko", "unconfirmedNext", "unconfirmedAlone"],
    about: "A message whose delivery Dure could not confirm: the line under it with Retry, in Korean and in a narrow pane, the same once its person sent a newer message, and a page that does not hold the message",
  },
  "chat-next-turn-settings": {
    page: "scripts/qa/chat-next-turn-settings.fixture.html",
    viewport: { width: 900, height: 560 },
    scenes: [
      "waiting", "confirmed", "turn", "turn-picked", "narrow", "menu-model", "menu-permissions",
      "claude-menu", "claude-turn-menu", "claude-turn-picked", "claude-confirmed", "claude-narrow",
    ],
    about: "A Codex or Claude Chat that takes a pick of its model and effort without a restart: a pick waiting, confirmed, one made during a turn, and what a pick does, said in its menu",
  },
  "grok-model-catalog": {
    page: "scripts/qa/grok-model-catalog.fixture.html",
    viewport: { width: 760, height: 480 },
    scenes: ["unsupported", "not-signed-in", "dialog", "dialog-invalid", "models-few", "models-many"],
    about: "Grok Build model menu states: older CLI without a listing, missing login, custom model dialog (valid and invalid), and loaded catalogs with few and many models",
  },
  "iphone-mirroring": {
    page: "scripts/qa/iphone-mirroring.fixture.html",
    viewport: { width: 440, height: 900 },
    about: "The iPhone panel beside a sample phone screen",
  },
  "work-resting": {
    ...restingTerminal,
    viewport: { width: 1100, height: 760 },
    about: "A resting terminal's transcript and first message box in Work, in English and Korean",
  },
  "work-resting-narrow": {
    ...restingTerminal,
    viewport: { width: 440, height: 760 },
    about: "The same resting terminal in a narrow Work window",
  },
  "agent-update-1100": {
    ...agentUpdate,
    viewport: { width: 1100, height: 760 },
    about: "A working terminal agent's update offer in its large window in English and Korean",
  },
  "agent-update-720": {
    ...agentUpdate,
    viewport: { width: 720, height: 760 },
    about: "The same large-window update offer at 720px",
  },
  "agent-update-progress": {
    ...agentUpdateProgress,
    viewport: { width: 1100, height: 760 },
    about: "The corner's agent update progress with the hint on its × open, while the update runs and once it stopped, in English and Korean",
  },
  "agent-update-progress-narrow": {
    ...agentUpdateProgress,
    viewport: { width: 380, height: 760 },
    about: "The same agent update progress and hint in a narrow window",
  },
  "native-conversation-launch": {
    page: "scripts/qa/native-conversation-launch.fixture.html",
    viewport: { width: 900, height: 640 },
    scenes: ["terminal", "empty", "few", "many", "narrow", "pending", "pending-narrow", "work", "work-pending", "work-elsewhere", "work-busy", "refused", "refused-narrow", "terminal-refused-busy", "work-refused-busy", "menu", "background", "scheduled", "work-background", "pending-ended", "pending-ended-menu", "chat-waits", "chat-scheduled", "chat-scheduled-menu", "chat-ended", "chat-ended-menu"],
    about: "A terminal agent's pane seen as Chat, and the agent in the Work view: toolbar, Conversation and composer with the launch pills, or the way to its pane, locked while the pane is busy, a pick it refused, the model menu saying a pick restarts the agent, a turn that ended with a shell or a scheduled prompt left, a pick that ended without applying, and a move into Chat that waits for the turn or for scheduled prompts, or ended without applying",
  },
  "pane-toolbar-responsive": {
    page: "scripts/qa/pane-toolbar-responsive.fixture.html",
    viewport: { width: 1440, height: 900 },
    about: "An agent pane's toolbar, a form selector and the chat composer",
  },
  "project-readers": {
    ...projectReaders,
    viewport: { width: 720, height: 740 },
  },
  "project-readers-narrow": {
    ...projectReaders,
    viewport: { width: 380, height: 1000 },
  },
  "project-accounts": {
    ...projectAccounts,
    viewport: { width: 760, height: 860 },
  },
  "project-accounts-narrow": {
    ...projectAccounts,
    viewport: { width: 380, height: 980 },
  },
  "settings-storage": {
    ...settingsStorage,
    viewport: { width: 760, height: 760 },
    about: "Settings → Storage worktrees: ignored-files rows, single/multi confirmations, post-removal result, one-time auto-remove offer, and auto-remove enabled with quiet history in English, Korean and French",
  },
  "project-move": {
    page: "scripts/qa/project-move.fixture.html",
    viewport: { width: 1000, height: 800 },
    about: "A conversation whose project moved",
  },
  "provider-cli-update": {
    page: "scripts/qa/provider-cli-update.fixture.html",
    viewport: { width: 980, height: 700 },
    about: "Agent CLI update results",
  },
  "provider-colors": {
    page: "scripts/qa/provider-colors.fixture.html",
    viewport: { width: 1440, height: 1500 },
    about: "Every provider in the Work list, New run control and Chat header, with Claude status separation",
  },
  "quick-message": {
    page: "scripts/qa/quick-message.fixture.html",
    viewport: { width: 640, height: 520 },
    scenes: [
      "chosen", "picker", "files", "sending", "refused", "none", "short", "short-picker",
      "picture", "picture-screen", "picture-taken", "picture-pasted", "picture-before", "picture-denied", "picture-failed",
    ],
    about:
      "The quick message box over a made-up main window: its recipient, picker, files, Send, a refusal, a window too short for it, and its picture button, a picture in the draft and the lines for one not taken",
  },
  "quick-message-settings": {
    page: "scripts/qa/quick-message-settings.fixture.html",
    viewport: { width: 720, height: 260 },
    scenes: ["not-set", "recording", "held", "taken", "unsupported", "invalid", "pending", "conflict"],
    about:
      "Settings → Shortcuts → Quick message: no key, recording, held, held by another app, no system-wide keys, refused, not answered yet, and a conflict",
  },
  "remote-account-sign-in": {
    page: "scripts/qa/remote-account-sign-in.fixture.html",
    viewport: { width: 760, height: 620 },
    scenes: ["menu-empty", "menu-few", "menu-many", "settings", "settings-local", "name", "code", "paste", "failed", "finishing", "done",
      "menu-few-ko", "settings-ko", "settings-local-ko", "name-ko", "code-ko", "paste-ko", "failed-ko"],
    about: "Adding an account on a remote backend and signing one in again: the account menu, Settings → Accounts, and the dialog in each state",
  },
  "whats-new": {
    page: "scripts/qa/whats-new.fixture.html",
    viewport: { width: 760, height: 620 },
    viewportForScene: (scene) =>
      scene.startsWith("narrow") ? { width: 400, height: 620 } : /^(line|internal|ready-line)/.test(scene) ? { width: 760, height: 320 } : undefined,
    scenes: ["line", "three", "long", "all", "narrow", "narrow-line", "internal", "settings", "ready-line", "ready", "narrow-ready-line", "card"].flatMap((scene) => [scene, `${scene}-ko`]),
    about: "After an update: the line that says what is installed, the list it opens over three versions, over many with and without each group's rest, in a narrow window and with only internal changes, and the same list in Settings → App updates. Before one: the line that says what is ready, its list, and the update card with it",
  },
  "sign-in-expiry-notice": {
    page: "scripts/qa/sign-in-expiry-notice.fixture.html",
    viewport: { width: 460, height: 360 },
    scenes: ["one", "few", "many", "one-ko", "few-ko"],
    about: "Bundled 3-day sign-in expiry corner notice with one, few, and many expiring logins",
  },
  "account-folder-conflict": {
    page: "scripts/qa/account-folder-conflict.fixture.html",
    viewport: { width: 480, height: 640 },
    scenes: ["menu", "empty", "few", "many", "few-ko"],
    about: "Account switcher disclosing an occupied target folder (Folder in use) and offering an alternative account and separate sign-in",
  },
  "schedule-pauses": { ...schedulePauses, viewport: { width: 1000, height: 900 } },
  "schedule-pauses-narrow": { ...schedulePauses, viewport: { width: 360, height: 900 } },
  "schedule-workspace": {
    page: "scripts/qa/schedule-workspace.fixture.html",
    viewport: { width: 1000, height: 900 },
    about: "A schedule's trigger, agent and result steps",
  },
  "ssh-config-routes": {
    page: "scripts/qa/ssh-config-routes.fixture.html",
    viewport: { width: 480, height: 1200 },
    scenes: ["dialog", "dialog-refused"],
    about: "Add SSH Host dialog with config aliases and the routes they go through",
  },
  "space-pane-controls": {
    page: "scripts/qa/space-pane-controls.fixture.html",
    viewport: { width: 1360, height: 780 },
    about: "Space and pane controls",
  },
  "work-backend-loop": {
    page: "scripts/qa/work-backend-loop.fixture.html",
    viewport: { width: 960, height: 640 },
    viewportForScene: (scene) =>
      scene === "narrow"
        ? { width: 360, height: 640 }
        : scene === "report"
          ? { width: 960, height: 780 }
          : undefined,
    scenes: ["local", "narrow", "server", "multiple", "report"],
    about: "Failing backend background-loop notice in Work (wide, narrow, remote server, multiple loops) and its error report preview dialog (#5641)",
  },
  "work-backend-start": {
    page: "scripts/qa/work-backend-start.fixture.html",
    viewport: { width: 1200, height: 640 },
    scenes: ["starting", "up", "failed", "starting-unread", "failed-unread", "starting-chat", "failed-chat"],
    about: "The first screen while this computer's backend starts, once it is up, and after its start failed: Work's list, a conversation with its message box and About; a list with nothing in it yet, and a chat",
  },
  "work-decisions": {
    page: "scripts/qa/work-decisions.fixture.html",
    viewport: { width: 900, height: 640 },
    scenes: ["offer", "kept", "left", "few", "many", "removed"],
    about: "What the person decided for a project: the line under an answered question, and the list from the count in the conversation's head",
  },
  "work-search": {
    page: "scripts/qa/work-search.fixture.html",
    viewport: { width: 1100, height: 760 },
    scenes: ["many", "few", "none", "missed", "opened", "unlisted", "unlisted-ko", "same-day", "same-day-ko"],
    about: "Work message search with many, few or no matches, missed servers, an opened message and agents of one name the app no longer lists",
  },
  "work-conversation-wait": {
    page: "scripts/qa/work-failed-start.fixture.html",
    viewport: { width: 900, height: 520 },
    scenes: ["busy", "busy-narrow", "away", "away-narrow", "transcript", "transcript-narrow",
      "busy-ko", "busy-narrow-ko", "away-ko", "away-narrow-ko", "transcript-ko", "transcript-narrow-ko"],
    about: "A slow or unreachable backend in Work and a slow server in an agent transcript, wide and narrow in English and Korean",
  },
  "work-list-delivery": {
    page: "scripts/qa/work-list-delivery.fixture.html",
    viewport: { width: 304, height: 330 },
    scenes: ["en", "ko"],
    about: "The Work list at its narrowest with rows about the person's own message: delivery not confirmed for an agent that isn't running and for one that is, a message that waits, and an agent at work",
  },
  "work-failed-start": {
    page: "scripts/qa/work-failed-start.fixture.html",
    viewport: { width: 900, height: 520 },
    scenes: ["failed", "cut", "retrying", "remove", "menu", "ended", "narrow", "waits", "waits-narrow", "declined", "declined-menu"],
    about: "An agent whose start failed: its row in the Work list, and why over its conversation's box with Try again and Remove; one that waits about its folder, and one whose folder wasn't trusted",
  },
  "work-goes-on": {
    page: "scripts/qa/work-goes-on.fixture.html",
    viewport: { width: 900, height: 520 },
    scenes: ["lost", "overloaded", "server", "unknown", "unreached", "gave-up", "many", "narrow", "lost-ko", "unreached-ko", "many-ko", "narrow-ko", "unheard", "unheard-narrow", "unheard-ko", "unheard-narrow-ko"],
    about: "A terminal agent that goes on by itself after a passing fault: its row and the line with its two buttons, by cause, while the provider is out of reach, and once Dure gave up; and one that restarted and never got the message to go on",
  },
  "work-corner-1440": { ...workCorner, viewport: { width: 1440, height: 800 } },
  "work-corner-1000": { ...workCorner, viewport: { width: 1000, height: 800 } },
  "work-corner-720": { ...workCorner, viewport: { width: 720, height: 800 } },
  "work-goes-on-with": {
    page: "scripts/qa/work-goes-on.fixture.html",
    viewport: { width: 900, height: 520 },
    scenes: ["limit", "unsent", "unread", "folder", "untold", "held", "moved", "allowed", "rule-chats", "rule-terminals", "rule-both", "back-limit", "back-moving", "back-unsent", "back-folder", "back-untold", "back-arrived"].flatMap((state) => ["", "-narrow", "-ko", "-narrow-ko"].map((as) => `${state}${as}`)),
    about: "A terminal agent at its limit that another provider can go on with: the button, why a press didn't move it, one that moved and wasn't told what to go on with, a move by itself that waits for unsent text, the line of a move with its offer and once it was taken, the settings' row for each kind it is on for, and the way back from Codex to Claude Code",
  },
  "work-both-limits": {
    page: "scripts/qa/work-goes-on.fixture.html",
    viewport: { width: 900, height: 520 },
    scenes: ["both", "both-own", "back-both"].flatMap((state) => ["", "-narrow", "-ko", "-narrow-ko"].map((as) => `${state}${as}`)),
    about: "An agent whose own provider and the other one are both at their limits: the line that names the other provider where that limit resets first, each way, and the plain one where its own does",
  },
  "work-go-on-menu": {
    page: "scripts/qa/work-goes-on.fixture.html",
    viewport: { width: 900, height: 760 },
    scenes: ["menu-title", "menu-row", "menu-plan", "menu-stop", "menu-wait", "menu-project"].flatMap((state) => [state, `${state}-ko`]),
    about: "A Chat at rest that another provider can go on with: its logins from the title's and the row's menu, why it can't go in Plan, and the questions before a move stops its work, or waits for its end, or leaves the project's accounts",
  },
  "work-quiet": {
    page: "scripts/qa/work-heavy-turn.fixture.html",
    viewport: { width: 900, height: 520 },
    scenes: ["quiet"],
    about: "A foreground turn with no terminal output and little CPU use for over an hour",
  },
  "work-heavy-turn": {
    page: "scripts/qa/work-heavy-turn.fixture.html",
    viewport: { width: 900, height: 520 },
    scenes: ["empty", "few", "many", "narrow", "few-ko", "settings-auto", "settings-busy", "settings-limit", "settings-auto-ko"],
    about: "Work waiting line and Settings › Agents limit for dure turn: empty, few, many, narrow, and Settings Auto/Busy/Limit states",
  },
  "work-start-queue": {
    page: "scripts/qa/work-start-queue.fixture.html",
    viewport: { width: 920, height: 560 },
    scenes: ["few", "many", "server", "server-ko", "narrow", "detail-limit", "detail-removed-account", "composer-limited", "few-ko", "settings-auto", "settings-limit", "settings-auto-ko"],
    about: "Work waiting-in-line band (local and server), detail pane, Start when there is room composer action, and Settings › Agents working-agents limit (#4858)",
  },
  "work-unfinished": {
    page: "scripts/qa/work-unfinished.fixture.html",
    viewport: { width: 900, height: 520 },
    scenes: ["empty", "few", "stopped", "many", "narrow", "few-ko", "many-ko", "claim", "claim-four", "claim-interrupted", "claim-ended", "claim-long", "claim-four-ko"],
    about: "Work list and conversation bar for unfinished agents and issues without a worker, including an interrupted start, an ended worker, a narrow column and Korean",
  },
  "work-teammate": {
    page: "scripts/qa/work-questions.fixture.html",
    viewport: { width: 760, height: 660 },
    viewportForScene: (scene) => scene.endsWith("-narrow") ? { width: 390, height: 680 }
      : scene === "teammate-guest" ? { width: 1190, height: 710 } : undefined,
    scenes: ["teammate-off", "teammate-invite", "teammate-link", "teammate-waiting", "teammate-question",
      "teammate-answer", "teammate-answer-narrow", "teammate-warning", "teammate-guest"],
    about: "A teammate's question in Work, the owner reviewing it and the proposed reply",
  },
  "work-questions": {
    page: "scripts/qa/work-questions.fixture.html",
    viewport: { width: 900, height: 960 },
    viewportForScene: (scene) => scene.endsWith("-narrow") ? { width: 400, height: 960 } : undefined,
    scenes: [
      "one", "three", "partly", "sent", "not-taken", "answered", "kept",
      ...["choices", "choices-long", "choices-sent", "choices-refused", "choices-ko"]
        .flatMap((scene) => [scene, scene + "-narrow"]),
    ],
    about: "Question cards in Work and suggested replies under ordinary messages, including long labels, a sent reply and a refusal",
  },
  "work-message-edit": {
    page: "scripts/qa/work-not-delivered.fixture.html",
    viewport: { width: 900, height: 420 },
    scenes: ["edit-box", "edit-saved", "edit-read", "edit-delete", "edit-telling", "edit-told"],
    about: "Editing a Work message, waiting for the agent, its read receipt and deletion before and after the agent is told",
  },
  "work-not-delivered": {
    page: "scripts/qa/work-not-delivered.fixture.html",
    viewport: { width: 900, height: 420 },
    scenes: ["person-prompt", "agent-exited", "write-failed", "unconfirmed", "again", "person-prompt-ko"],
    about: "A first message its agent never got, by why, or may not have received, with Send again, and once it was sent again",
  },
  "work-secret": {
    page: "scripts/qa/work-secret.fixture.html",
    viewport: { width: 900, height: 640 },
    scenes: ["give", "short", "held", "held-ko", "used", "gone", "server-once", "server-kept", "server-kept-ko", "server-keep", "server-keep-ko", "server-ahead", "server-ahead-ko", "server-lost", "server-retry", "elsewhere", "elsewhere-ko", "phone", "phone-ko", "unnamed", "declined", "declined-ko", "kept", "kept-ko", "kept-other", "kept-other-ko", "kept-two", "kept-two-ko", "kept-type", "kept-type-ko", "kept-locked", "kept-locked-ko", "kept-ahead", "kept-ahead-ko"],
    about: "The card of a password, key or code an agent's command asks for: given once, held, used, declined, where it can't be given, and with values kept for the project",
  },
  "work-pull-requests": {
    page: "scripts/qa/work-pull-requests.fixture.html",
    viewport: { width: 832, height: 440 },
    scenes: ["en", "ko"].flatMap((language) =>
      ["wide", "narrow"].flatMap((width) => ["off", "on"].map((choice) => `${language}-${width}-${choice}`)),
    ),
    about: "An agent's menu with Follow its pull request off and on, beside its lead's Team tab, where an open pull request says that its checks failed",
  },
  "work-side": {
    page: "scripts/qa/work-side.fixture.html",
    viewport: { width: 1200, height: 760 },
    scenes: ["work", "work-narrow", "work-approval", "work-terminal", "team", "team-servers", "team-unmanaged", "team-unmanaged-one", "team-progress", "team-progress-narrow", "team-progress-ko", "team-solo", "files", "file-preview", "file-preview-log", "file-preview-html", "about", "about-kept", "about-kept-all", "about-kept-failed", "about-kept-all-failed"],
    about: "A Work conversation with its right-side tabs open (Work, narrow Work, Work approval card, Work terminal, Team, Team with agents on a server, Team while a server's agents have no manager, Files, File previews, About, and About with a change kept for the working agent: its model, all of model, effort and account, and either one not applied)",
  },
  "work-side-apps": {
    page: "scripts/qa/work-side.fixture.html",
    viewport: { width: 1200, height: 760 },
    scenes: ["about-apps", "about-apps-narrow"].flatMap((state) => [state, `${state}-ko`]),
    about: "About with two mail accounts, one needing Reconnect, an issue tracker and an app added by address, wide and narrow",
  },
  "work-side-move": {
    page: "scripts/qa/work-side.fixture.html",
    viewport: { width: 1200, height: 760 },
    scenes: ["about-move", "about-move-failed"].flatMap((state) => [state, `${state}-ko`]),
    about: "About for a working agent that goes on with another provider when its turn ends, and for one whose move wasn't made",
  },
  "chat-dictation": {
    page: "scripts/qa/chat-dictation.fixture.html",
    viewport: { width: 640, height: 220 },
    scenes: ["download", "download-ko", "installed", "installed-ko"],
    about: "Slow CPU dictation in a composer with a faster model to download or already installed",
  },
  "settings-dictation": {
    page: "scripts/qa/settings-dictation.fixture.html",
    viewport: { width: 760, height: 760 },
    scenes: ["ready", "ready-ko", "downloading", "downloading-ko", "failed", "failed-ko", "fresh", "fresh-ko", "cpu", "cpu-ko"],
    about: "Settings › Appearance & language › Dictation speech model picker: ready with installed choices, downloading while active dictation runs, failed download keeping previous model, fresh install, and a CPU default with Turbo still in use",
  },
  "settings-dictation-narrow": {
    page: "scripts/qa/settings-dictation.fixture.html",
    viewport: { width: 320, height: 760 },
    scenes: ["ready", "ready-ko", "downloading", "failed"],
    about: "Settings › Appearance & language › Dictation speech model picker in a narrow layout",
  },
  "macos-perms": {
    page: "scripts/qa/macos-perms.fixture.html",
    viewport: { width: 760, height: 960 },
    scenes: [
      "v26-not-allowed",
      "v27-not-allowed",
      "v273-not-allowed",
      "v273-allowed",
      "v273-not-allowed-ko",
      "v273-allowed-ko",
      "local-network-notice-ask",
      "local-network-notice-blocked",
    ],
    about: "Settings › macOS permissions on macOS 26, 27.0 and 27.3 and the one-time macOS Local Network notice",
  },
  "macos-perms-narrow": {
    page: "scripts/qa/macos-perms.fixture.html",
    viewport: { width: 420, height: 860 },
    scenes: ["v273-not-allowed", "v273-allowed", "v273-not-allowed-ko", "v273-allowed-ko"],
    about: "Settings › macOS permissions on macOS 27.3 in a narrow layout",
  },
  "work-versions": {
    page: "scripts/qa/work-versions.fixture.html",
    viewport: { width: 900, height: 760 },
    scenes: ["none", "one", "three", "open", "answered", "three-ko", "answered-ko"],
    about: "A picture an agent sent again because it changed: sent once, with one and with two earlier versions folded, both open, and one the person answered, which stays with a line to the newer one",
  },
  "usage-by-agent": {
    page: "scripts/qa/usage-by-agent.fixture.html",
    viewport: { width: 780, height: 920 },
    scenes: ["full-en", "full-ko", "partial-prior-en", "partial-prior-ko", "older-host-en", "older-host-ko"],
    about: "Settings › Stats and usage › Usage by agent with own/fork/unknown split, model and login detail, incomplete prior span, and older-host fallback in English and Korean",
  },
  "work-pinned-reorder": {
    page: "scripts/qa/work-pinned-reorder.fixture.html",
    viewport: { width: 304, height: 500 },
    viewportForScene: (scene) =>
      scene === "menu" ? { width: 520, height: 560 } : undefined,
    scenes: ["drag-reorder", "drag-pin", "menu"],
    about: "Work Pinned group during drag reorder, dragging an unpinned row into Pinned, and Move up / Move down in the row menu (#5685)",
  },
});

export const UI_CAPTURE_USAGE = `Usage: pnpm ui:capture <fixture> [--before [<ref>]]
       pnpm ui:capture --list

Captures <fixture> in English, light and dark, in Chromium with no native app.
--before also captures it from the merge-base with main (or from <ref>) in a
temporary checkout, so the images show the change before and after.`;

/** The command line as `{ help: true }`, `{ list: true }` or
 * `{ fixture, before }`, where `before` is null, `{ ref: null }` for the
 * merge-base, or `{ ref }`. */
export function parseUiCaptureArguments(argv) {
  if (argv.length === 1 && (argv[0] === "--help" || argv[0] === "-h")) return { help: true };
  if (argv.length === 1 && argv[0] === "--list") return { list: true };
  const [fixture, flag, ref, ...rest] = argv;
  if (fixture === undefined || fixture.startsWith("-")) {
    throw new Error(`Name a fixture to capture.\n\n${UI_CAPTURE_USAGE}`);
  }
  if (!Object.hasOwn(UI_CAPTURE_FIXTURES, fixture)) {
    throw new Error(
      `There is no fixture named ${fixture}. Fixtures: ${Object.keys(UI_CAPTURE_FIXTURES).join(", ")}.`,
    );
  }
  if (flag === undefined) return { fixture, before: null };
  if (flag !== "--before" || rest.length > 0 || ref?.startsWith("-")) {
    throw new Error(`Unexpected arguments: ${argv.slice(1).join(" ")}\n\n${UI_CAPTURE_USAGE}`);
  }
  return { fixture, before: { ref: ref ?? null } };
}

/** One line per fixture, for --list. */
export function uiCaptureFixtureList() {
  const width = Math.max(...Object.keys(UI_CAPTURE_FIXTURES).map((name) => name.length));
  return Object.entries(UI_CAPTURE_FIXTURES)
    .map(([name, { about }]) => `${name.padEnd(width)}  ${about}`)
    .join("\n");
}

/** What a capture of `fixture` shows: each of its scenes (null for a page of
 * one) in each theme. */
export function uiCaptureViews(fixture) {
  return (fixture.scenes ?? [null]).flatMap((scene) =>
    UI_CAPTURE_THEMES.map((theme) => ({ scene, theme })),
  );
}

/** `light.png` for a single capture; `before-light.png` and
 * `after-light.png` for a comparison; a scene's name first, as in
 * `few-light.png` and `before-few-light.png`. */
export function uiCaptureFileName(stage, theme, scene = null) {
  return [stage, scene, theme].filter((part) => part !== null).join("-") + ".png";
}
