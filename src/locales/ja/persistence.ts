export const persistence: Record<string, string> = {
	"persistence.recovery.failed": "保存データの復旧に失敗しました: {error}",
	"persistence.recovery.corruptBackupKept": "保存データが破損していたため、{name}:corrupt-backup に保管しました。",
	"persistence.recovery.hydrationFailed": "保存データを読み込めなかったため、このセッション中の変更は保存されません。保存データはそのまま残し、{name}:hydration-failed-backup にコピーを保管しました。({error})",
	"persistence.recovery.databaseRestoredFromBackup": "保存されたワークスペースデータベースが破損していたため、{quarantine} に退避し、バックアップ {snapshot} から復元しました。",
	"persistence.recovery.databaseResetNoBackup": "保存されたワークスペースデータベースが破損していたため、{quarantine} に退避しました。backups/app-state に利用できるバックアップはありませんでした。",
	"persistence.windowClose.failedCloseAgain": "最新のウィンドウ状態を保存できませんでした。それでも終了するには、もう一度ウィンドウを閉じてください。",
	"persistence.guard.emptyOverNonEmpty": "ブロック: 入力済み状態を空の状態で上書きすることを拒否します",
};
