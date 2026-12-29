export const ipc: Record<string, string> = {
	"ipc.dureRun.antigravityFirstSetup":
		"{account} の Antigravity の初期設定が完了していません。このアカウントでタスクなしのエージェントを起動し、ターミナルで質問に答えるか、このエージェントを Chat として起動してください。その後、もう一度お試しください。",
	"ipc.dureRun.antigravityUnchanged":
		"変更はありません。{account} の Antigravity の初期設定が完了していません。このアカウントでタスクなしのエージェントを起動し、ターミナルで質問に答えてから、もう一度お試しください。",
	"ipc.dureRun.antigravitySchedule": "Antigravity の初期設定が完了していません。",
	"ipc.dureRun.antigravitySetupInTerminal":
		"{account} の Antigravity の初期設定が完了していません。エージェントのターミナルで質問に答えてください。タスクは再送しないでください。",
	"ipc.dureRun.providerNotFound":
		"このエージェントを実行する場所に CLI がインストールされていないか、PATH にありません。インストールしてから、もう一度お試しください。",
	"ipc.dureRun.providerNotExecutable":
		"プロバイダーの実行ファイルを実行できません。実行ホストのパスと実行権限を確認してから、このリクエストを再試行してください。",
	"ipc.dureRun.providerLookupFailed":
		"実行ホストでプロバイダーの実行ファイルを確認できませんでした。パスとアクセス権限を確認してから、このリクエストを再試行してください。",
	"ipc.dureRun.providerPathMissing":
		"実行ホストの PATH が利用できません。PATH を復元してから、このリクエストを再試行してください。",
	"ipc.browser.invalidResponse":
		"ブラウザーの状態を読み取れませんでした。paneを更新してください。",
	"ipc.browser.connectionChanged":
		"ブラウザーの接続が変更されました。再接続してブラウザーを選択してください。",
	"ipc.browser.unavailable":
		"このブラウザーは利用できなくなりました。再接続してブラウザーを選択してください。",
	"ipc.browser.developmentRequired": "Browserを使うには、選択したサーバーを更新して再接続してください。",
	"ipc.browser.runtimeRequired": "このサーバーでBrowserを使うには、ブラウザーのランタイムをダウンロードしてください。",
	"ipc.browser.requestFailed":
		"ブラウザーのリクエストが完了しませんでした。再試行する前に状態を確認してください。",
	"ipc.agentConversation.invalidResponse": "エージェント会話の応答が正しくありません。",
	"ipc.agentConversation.requestFailed": "エージェント会話のリクエストに失敗しました。",
	"ipc.agentRuntime.invalidResponse": "エージェントランタイムの応答が無効です。",
	"ipc.agentRuntime.requestFailed": "エージェントランタイムのリクエストに失敗しました。",
	"ipc.agentNotices.invalidResponse": "エージェントのメッセージの応答が正しくありません。",
	"ipc.agentNotices.requestFailed": "エージェントのメッセージのリクエストに失敗しました。",
	"ipc.agentConversation.deliveryUnconfirmed": "メッセージの送信を確認できませんでした。再送信する前に会話を確認してください。",
	"ipc.dureBackend.generationChanged": "Dureバックエンドの世代が変更されました。同じリクエストで再試行してください。",
	"ipc.dureBackend.operationNotListed": "このバージョンのDureではこの操作を実行できません。Dureをアップデートしてから、もう一度お試しください。",
	"ipc.dureBackend.projectRootUnsafe": "プロジェクトフォルダーは、自分が所有し、シンボリックリンクを含まない実際のパスで指定され、他のユーザーが書き込めないディレクトリである必要があります。フォルダーを修正するか別のフォルダーを選んでから再試行してください。",
	"ipc.dureBackend.sharedProjectAdvice": "他のアカウントが変更できるフォルダーを使うには、Dure のメインウィンドウで選択してください。",
	"ipc.dureBackend.sharedProjectAccount": "他のアカウントがこのフォルダーを変更でき、「{{account}}」がこのコンピューターにサインインできます。このフォルダーを使うには、Dure のメインウィンドウで選択してください。",
	"ipc.dureBackend.sharedProjectWarning": "このコンピューターの他のアカウントも、このフォルダー内のファイルを変更できます。",
	"ipc.dureBackend.sharedProjectUse": "そのまま使う",
	"ipc.dureBackend.sharedProjectChoose": "別のフォルダーを選ぶ",
	"ipc.dureBackend.projectRootWritableByOthers": "他のユーザーがこのプロジェクトフォルダーに書き込めるため、Dureはここでエージェントを実行しません。chmod go-w <project-folder> で書き込み権限を削除してから再試行してください。グループ書き込みは、フォルダーのグループが自分のプライベートグループである場合のみ許可されます。",
	"ipc.dureBackend.stoppedOnTheWay": "踏み台ホストを経由してバックエンドに接続できませんでした。理由は「設定」→「{page}」で確認できます。",
	"ipc.dureCoordinator.bindingMismatch": "コーディネーターバインディングの応答が現在のペインと一致しません。",
	"ipc.dureDelegation.invalidResponse": "Dureバックエンドが無効な委任応答を返しました。",
	"ipc.dureDelegation.receiptMismatch": "Dureバックエンドがリクエストと一致しない委任レシートを返しました。",
	"ipc.dureDelegation.requestFailed": "Dureの委任リクエストに失敗しました。",
	"ipc.dureDispatch.inspectionReceiptMismatch": "Dure Dispatchの検査レシートが正確なセッションと一致しません。",
	"ipc.dureDispatch.rebindReceiptMismatch": "Dure Dispatchの再バインドレシートがジャーナルで選択されたセッションと一致しません。",
	"ipc.dureOrchestration.apiResponseMismatch": "DureオーケストレーションAPIの応答がリクエストと一致しません。",
	"ipc.dureOrchestration.authorityGenerationChanged": "Dureオーケストレーション権限の世代が変更されたため、受信トレイを再同期します。",
	"ipc.dureOrchestration.invalidResponse": "Dureオーケストレーションの応答形式が正しくありません。",
	"ipc.dureOrchestration.receiptContractMismatch": "Dureオーケストレーションのレシートが契約と一致しません。",
	"ipc.dureOrchestration.requestFailed": "Dureオーケストレーションのリクエストに失敗しました。",
	"ipc.dureOrchestration.responseMismatch": "Dureオーケストレーションの応答がリクエストと一致しません。",
	"ipc.dureRun.invalidResponse": "Dureバックエンドが無効なRun応答を返しました。",
	"ipc.dureRun.promptUncertain": "エージェントは起動しましたが、プロンプトを受け取った確認がありません。再送する前にターミナルを確認してください。",
	"ipc.dureRun.receiptMismatch": "Dureバックエンドがリクエストと一致しないRunレシートを返しました。",
	"ipc.dureRun.requestFailed": "DureバックエンドへのRunリクエストに失敗しました。",
	"ipc.browser.installationFailed": "ブラウザーのインストールが完了しませんでした。接続を確認して、もう一度インストールしてください。",
	"ipc.browser.platformUnavailable": "Browserは現在Apple Silicon Macでのみ利用できます。",
	"ipc.browser.profileNeedsRecovery": "以前のブラウザーの終了確認を待っています。プロファイルを復旧して所有状態を確認し、保存済みのログイン情報を保持します。",
	"ipc.browser.profileRestartRequired": "作業を保存し、このサーバーを実行しているコンピューターを再起動してから、プロファイルをもう一度復旧してください。Dureだけの再起動では不十分です。保存済みのログイン情報は保持されます。",
	"ipc.browser.profileOwnerLive": "このプロファイルには実行中の所有者がいるか、復旧が進行中です。所有元のサーバーでブラウザーを閉じてから、もう一度復旧してください。",
	"ipc.browser.profileRecoveryUnconfirmed": "プロファイルへの書き込みプロセスを確認できませんでした。プロファイルをそのまま保持し、サーバーの診断を確認してください。",
};
