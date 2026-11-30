import type { EnglishTranslationDictionary } from "@/lib/settings/englishTranslationRegistry";

/**
 * Korean source text that bundled plugins hand to t() as a data key: manifest
 * descriptions and setting titles, descriptions and option labels. These are
 * the only Korean keys left in the desktop catalogs: i18nCoverage.test.ts fails
 * on a Korean key that no t() call or bundled plugin file produces. The
 * fragment goes away once bundled plugins localize this copy with
 * LocalizedText (cleanup backlog #889, S59).
 */
export const bundledPluginKeysEnglishTranslations = {
	// plugins/core/dure-plugin.json
	"Dure가 직접 렌더링하고 실행하는 기본 workflow contribution입니다.":
		"Built-in workflow contributions that Dure renders and executes directly.",
	// plugins/beads/dure-plugin.json
	"Beads 패키지에는 Codex와 Claude Code 연동 플러그인이 함께 포함되어 있습니다.":
		"The Beads package includes integration plugins for Codex and Claude Code.",
	// plugins/beads/contributions/settings.json
	"변경 확인 주기": "Change polling interval",
	"활성 workspace에서 Beads 변경을 다시 확인하는 간격입니다.":
		"How often to check active workspaces for Beads changes.",
	"기본 이슈 보기": "Default issue view",
	"Beads 패널을 열었을 때 처음 표시할 이슈 목록입니다.":
		"The issue list shown when the Beads panel opens.",
	"진행 가능한 작업": "Ready work",
	"모든 열린 작업": "All open work",
	"Pane별 claim 표시": "Show claims by pane",
	"Beads 사이드 패널과 각 agent pane에 현재 Workspace의 claim 상태를 표시합니다.":
		"Shows claim status in the Beads sidebar and each agent pane for the current workspace.",
	"Beads 알림": "Beads notifications",
	"사람의 결정이 필요하거나 blocker가 바뀌면 Dure 알림을 표시합니다.":
		"Show a Dure notification when a human decision is needed or blockers change.",
	"Codex 플러그인 설치 범위": "Codex plugin installation scope",
	"Dure가 Codex용 Beads 플러그인을 맞출 기본 범위입니다.":
		"The default scope where Dure reconciles the Beads plugin for Codex.",
	"Dure 관리형 프로필": "Dure-managed profiles",
	"Claude 플러그인 설치 범위": "Claude plugin installation scope",
	"Dure가 Claude Code용 Beads 플러그인을 맞출 기본 범위입니다.":
		"The default scope where Dure reconciles the Beads plugin for Claude Code.",
	사용자: "User",
} satisfies EnglishTranslationDictionary;
