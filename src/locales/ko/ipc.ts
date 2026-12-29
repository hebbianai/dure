export const ipc: Record<string, string> = {
	"ipc.dureRun.antigravityFirstSetup":
		"{account} 계정의 Antigravity 첫 설정이 끝나지 않았습니다. 이 계정으로 작업 없이 에이전트를 시작해 터미널에서 질문에 답하거나, 이 에이전트를 Chat으로 시작하세요.",
	"ipc.dureRun.antigravityUnchanged":
		"변경된 사항이 없습니다. {account} 계정의 Antigravity 첫 설정이 끝나지 않았습니다. 이 계정으로 작업 없이 에이전트를 시작해 터미널에서 질문에 답한 뒤 다시 시도하세요.",
	"ipc.dureRun.antigravitySchedule": "Antigravity 첫 설정이 끝나지 않았습니다.",
	"ipc.dureRun.antigravitySetupInTerminal":
		"{account} 계정의 Antigravity 첫 설정이 끝나지 않았습니다. 에이전트의 터미널에서 질문에 답하세요. 작업을 다시 보내지 마세요.",
	"ipc.dureRun.providerNotFound":
		"이 에이전트를 실행할 곳에 CLI가 설치되어 있지 않거나 PATH에 없습니다. 설치한 뒤 다시 시도하세요.",
	"ipc.dureRun.providerNotExecutable":
		"provider 실행 파일을 실행할 수 없습니다. 실행 호스트의 파일 경로와 실행 권한을 확인한 뒤 이 요청을 다시 시도하세요.",
	"ipc.dureRun.providerLookupFailed":
		"실행 호스트에서 provider 실행 파일을 확인하지 못했습니다. 경로와 접근 권한을 확인한 뒤 이 요청을 다시 시도하세요.",
	"ipc.dureRun.providerPathMissing":
		"실행 호스트의 PATH를 사용할 수 없습니다. PATH를 복원한 뒤 이 요청을 다시 시도하세요.",
	"ipc.browser.invalidResponse":
		"브라우저 상태를 읽지 못했습니다. pane을 새로고침하세요.",
	"ipc.browser.connectionChanged":
		"브라우저 연결이 변경되었습니다. 다시 연결한 뒤 브라우저를 선택하세요.",
	"ipc.browser.unavailable":
		"이 브라우저를 더 이상 사용할 수 없습니다. 다시 연결한 뒤 브라우저를 선택하세요.",
	"ipc.browser.developmentRequired": "Browser를 사용하려면 선택한 서버를 업데이트한 뒤 다시 연결하세요.",
	"ipc.browser.runtimeRequired": "이 서버에서 Browser를 사용하려면 브라우저 런타임을 다운로드하세요.",
	"ipc.browser.requestFailed":
		"브라우저 요청이 완료되지 않았습니다. 다시 시도하기 전에 상태를 확인하세요.",
	"ipc.agentConversation.invalidResponse": "에이전트 대화 응답이 올바르지 않습니다.",
	"ipc.agentConversation.requestFailed": "에이전트 대화 요청에 실패했습니다.",
	"ipc.agentRuntime.invalidResponse": "에이전트 런타임 응답이 올바르지 않습니다.",
	"ipc.agentRuntime.requestFailed": "에이전트 런타임 요청에 실패했습니다.",
	"ipc.agentNotices.invalidResponse": "에이전트 메시지 응답이 올바르지 않습니다.",
	"ipc.agentNotices.requestFailed": "에이전트 메시지 요청에 실패했습니다.",
	"ipc.agentConversation.deliveryUnconfirmed": "메시지 전달 여부를 확인하지 못했습니다. 다시 보내기 전에 대화를 확인하세요.",
	"ipc.dureBackend.generationChanged": "Dure 백엔드 세대가 변경되었습니다. 같은 요청으로 다시 시도하세요.",
	"ipc.dureBackend.operationNotListed": "이 버전의 Dure에서는 할 수 없는 작업입니다. Dure를 업데이트한 뒤 다시 시도하세요.",
	"ipc.dureBackend.projectRootUnsafe": "프로젝트 폴더는 본인이 소유하고 심볼릭 링크가 없는 실제 경로의 디렉터리여야 하며, 다른 사용자가 쓸 수 없어야 합니다. 폴더를 수정하거나 다른 폴더를 선택한 뒤 다시 시도하세요.",
	"ipc.dureBackend.sharedProjectAdvice": "다른 계정이 바꿀 수 있는 폴더를 사용하려면 Dure 메인 창에서 선택하세요.",
	"ipc.dureBackend.sharedProjectAccount": "다른 계정이 이 폴더를 바꿀 수 있고, “{{account}}” 계정이 이 컴퓨터에 로그인할 수 있습니다. 이 폴더를 사용하려면 Dure 메인 창에서 선택하세요.",
	"ipc.dureBackend.sharedProjectWarning": "이 컴퓨터의 다른 계정이 이 폴더의 파일을 바꿀 수 있습니다.",
	"ipc.dureBackend.sharedProjectUse": "그래도 사용",
	"ipc.dureBackend.sharedProjectChoose": "다른 폴더 선택",
	"ipc.dureBackend.projectRootWritableByOthers": "다른 사용자가 프로젝트 폴더에 쓸 수 있어 Dure가 여기에서 에이전트를 실행하지 않습니다. chmod go-w <project-folder>로 쓰기 권한을 제거한 뒤 다시 시도하세요. 그룹 쓰기는 폴더 그룹이 개인 그룹일 때만 허용됩니다.",
	"ipc.dureBackend.stoppedOnTheWay": "점프 호스트를 거쳐 백엔드에 연결하지 못했습니다. 설정 → {page}에서 이유를 볼 수 있습니다.",
	"ipc.dureCoordinator.bindingMismatch": "코디네이터 바인딩 응답이 현재 pane과 일치하지 않습니다.",
	"ipc.dureDelegation.invalidResponse": "Dure 백엔드가 올바르지 않은 위임 응답을 반환했습니다.",
	"ipc.dureDelegation.receiptMismatch": "Dure 백엔드가 요청과 일치하지 않는 위임 영수증을 반환했습니다.",
	"ipc.dureDelegation.requestFailed": "Dure 위임 요청에 실패했습니다.",
	"ipc.dureDispatch.inspectionReceiptMismatch": "Dure Dispatch inspection receipt가 exact Session과 일치하지 않습니다.",
	"ipc.dureDispatch.rebindReceiptMismatch": "Dure Dispatch rebind receipt가 journal-selected Sessions와 일치하지 않습니다.",
	"ipc.dureOrchestration.apiResponseMismatch": "Dure orchestration API 응답이 요청과 일치하지 않습니다.",
	"ipc.dureOrchestration.authorityGenerationChanged": "Dure orchestration authority 세대가 변경되어 Inbox를 다시 동기화합니다.",
	"ipc.dureOrchestration.invalidResponse": "Dure orchestration 응답 형식이 올바르지 않습니다.",
	"ipc.dureOrchestration.receiptContractMismatch": "Dure orchestration receipt가 계약과 일치하지 않습니다.",
	"ipc.dureOrchestration.requestFailed": "Dure orchestration 요청에 실패했습니다.",
	"ipc.dureOrchestration.responseMismatch": "Dure orchestration 응답이 요청과 일치하지 않습니다.",
	"ipc.dureRun.invalidResponse": "Dure 백엔드가 올바르지 않은 Run 응답을 반환했습니다.",
	"ipc.dureRun.promptUncertain": "에이전트는 시작됐지만 프롬프트를 받았다는 확인이 없습니다. 다시 보내기 전에 그 터미널을 확인하세요.",
	"ipc.dureRun.receiptMismatch": "Dure 백엔드가 요청과 일치하지 않는 Run 영수증을 반환했습니다.",
	"ipc.dureRun.requestFailed": "Dure 백엔드 Run 요청에 실패했습니다.",
	"ipc.browser.installationFailed": "브라우저 설치를 완료하지 못했습니다. 연결을 확인한 뒤 다시 설치하세요.",
	"ipc.browser.platformUnavailable": "브라우저는 현재 Apple Silicon Mac에서만 사용할 수 있습니다.",
	"ipc.browser.profileNeedsRecovery": "이전 브라우저의 종료 확인을 기다리고 있습니다. 프로필을 복구하여 소유 상태를 확인하고 저장된 로그인 정보를 유지하세요.",
	"ipc.browser.profileRestartRequired": "작업을 저장하고 이 서버가 실행 중인 컴퓨터를 재시작한 뒤 프로필을 다시 복구하세요. Dure만 재시작해서는 충분하지 않습니다. 저장된 로그인 정보는 유지됩니다.",
	"ipc.browser.profileOwnerLive": "이 프로필의 소유자가 아직 실행 중이거나 복구가 진행 중입니다. 해당 서버에서 브라우저를 닫은 뒤 다시 복구하세요.",
	"ipc.browser.profileRecoveryUnconfirmed": "프로필에 쓰는 프로세스를 확인할 수 없습니다. 프로필을 그대로 두고 서버 진단을 확인하세요.",
};
