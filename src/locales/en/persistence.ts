export const persistenceEnglishTranslations: Record<string, string> = {
	"persistence.recovery.failed": "Failed to recover saved data: {error}",
	"persistence.recovery.corruptBackupKept": "Saved data was corrupted; a recovery copy was kept at {name}:corrupt-backup.",
	"persistence.recovery.hydrationFailed": "Saved data could not be loaded, so changes made in this session will not be saved. The saved data was left untouched, with a copy at {name}:hydration-failed-backup. ({error})",
	"persistence.recovery.databaseRestoredFromBackup": "The saved workspace database was damaged and kept aside at {quarantine}. Restored from backup {snapshot}.",
	"persistence.recovery.databaseResetNoBackup": "The saved workspace database was damaged and kept aside at {quarantine}. No backup copy was available in backups/app-state.",
	"persistence.windowClose.failedCloseAgain": "Couldn't save the latest window state. Close again to exit anyway.",
	"persistence.guard.emptyOverNonEmpty": "Blocked: refusing to overwrite populated state with empty state",
};
