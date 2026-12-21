export const files: Record<string, string> = {
	"files.transfer.fileTooLarge": "'{name}'은 50MB를 넘어 전송할 수 없습니다",
	"files.transfer.duplicateName": "같은 이름의 파일이 이미 있습니다: {name}",
	"files.transfer.totalTooLarge": "파일 전체 크기는 50MB를 넘을 수 없습니다",
	"files.transfer.infoUnreadable": "파일 정보를 읽을 수 없습니다",
	"files.transfer.prepareInvalid": "파일 준비 결과가 올바르지 않습니다",
	"files.transfer.tooManyFiles": "파일은 한 번에 최대 5개까지 전송할 수 있습니다",
	"files.transfer.remoteUpdateRequired":
		"이 세션에 파일을 붙여넣으려면 연결된 서버의 Hmux를 업데이트하세요.",
	"files.transfer.sessionChanged":
		"업로드 중 세션 또는 SSH 연결이 바뀌었습니다. 파일을 다시 붙여넣으세요.",
	"files.transfer.processUnavailable":
		"컴퓨터가 너무 바빠 이 터미널에서 실행 중인 프로그램을 확인하지 못해 붙여넣지 않았습니다. 파일을 다시 붙여넣으세요.",
	"files.transfer.sshRouteUnsupported":
		"이 SSH 명령의 옵션은 파일 붙여넣기에서 안전하게 재사용할 수 없습니다. Dure의 SSH 연결로 대상 서버를 여세요.",
	"files.transfer.sshTransferUnsupported":
		"파일을 서버로 보내지 못했습니다. Windows용 Dure는 SSH를 실행 중인 터미널에서 아직 파일을 보낼 수 없으니, scp 등 다른 방법으로 서버에 복사하세요.",
	"files.message.more": "더 보기",
	"files.message.saveFailed": "파일을 저장하지 못했습니다",
	"files.message.cut": "처음 {size}만 보여 줍니다. 전체를 읽으려면 파일을 저장하세요.",
	"files.reveal.finder": "Finder에서 보기",
	"files.reveal.explorer": "탐색기에서 보기",
	"files.reveal.folder": "폴더에서 보기",
};
