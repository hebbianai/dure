//! What Claude Code accepts in the settings an account can have for itself.
//!
//! Claude leaves out a whole settings file over one value it doesn't accept, the
//! rules in it too. So only a value of a shape Dure knows is an account's own.
//! Anything else follows the home, a setting that is new in Claude as well
//! until it is added here. The shapes are those of Claude Code 2.1.351; a test
//! holds them to what it answered for right and wrong values.

use serde_json::Value;

pub(super) enum Shape {
    /// Claude goes by a value of its own where it doesn't know this one.
    Any,
    Text,
    FilledText,
    Switch,
    Number,
    /// A whole number, from this one on.
    Whole(u64),
    /// From 0 to 1.
    Share,
    /// More than 0, up to 1.
    SomeShare,
    /// A list of texts that say something.
    Texts,
    List(&'static Shape),
    OneOf(&'static [&'static str]),
    Either(&'static [Shape]),
    /// A table whose names somebody chose.
    Table(&'static Shape),
    /// A table of these names and no others, with whether each has to be there.
    Fields(&'static [(&'static str, bool, Shape)]),
}

impl Shape {
    pub(super) fn fits(&self, value: &Value) -> bool {
        match self {
            Self::Any => true,
            Self::Text => value.is_string(),
            Self::FilledText => value.as_str().is_some_and(|text| !text.is_empty()),
            Self::Switch => value.is_boolean(),
            Self::Number => value.is_number(),
            Self::Whole(least) => value.as_u64().is_some_and(|number| number >= *least),
            Self::Share => value.as_f64().is_some_and(|it| (0.0..=1.0).contains(&it)),
            Self::SomeShare => Self::Share.fits(value) && value.as_f64() != Some(0.0),
            Self::Texts => value
                .as_array()
                .is_some_and(|list| list.iter().all(|it| Self::FilledText.fits(it))),
            Self::List(shape) => value
                .as_array()
                .is_some_and(|list| list.iter().all(|it| shape.fits(it))),
            Self::OneOf(known) => value.as_str().is_some_and(|it| known.contains(&it)),
            Self::Either(shapes) => shapes.iter().any(|shape| shape.fits(value)),
            Self::Table(shape) => value
                .as_object()
                .is_some_and(|table| table.values().all(|value| shape.fits(value))),
            Self::Fields(fields) => value.as_object().is_some_and(|table| {
                let has = |name: &str| table.contains_key(name);
                fields.iter().all(|(name, must, _)| !must || has(name))
                    && table.iter().all(|(name, value)| {
                        let mut fields = fields.iter();
                        fields.any(|(field, _, shape)| field == name && shape.fits(value))
                    })
            }),
        }
    }

    /// The shape of the entry `name` of a table.
    fn of(&self, name: &str) -> Option<&Self> {
        match self {
            Self::Any => Some(self),
            Self::Table(shape) => Some(shape),
            Self::Fields(fields) => fields
                .iter()
                .find_map(|(field, _, shape)| (*field == name).then_some(shape)),
            _ => None,
        }
    }
}

/// The shape of the setting at `place`, none when Dure doesn't know it.
pub(super) fn shape_at(place: &[String]) -> Option<&'static Shape> {
    let (setting, within) = place.split_first()?;
    let (_, shape) = SETTINGS.iter().find(|(name, _)| name == setting)?;
    within.iter().try_fold(shape, |shape, name| shape.of(name))
}

/// An entry of `sandbox.credentials.files` and of its `envVars`. Claude takes
/// the mode `mask` as well, but an account's must not stand beside a `deny` of
/// the home for the same thing.
pub(super) const HIDDEN_FILE: Shape = Shape::Fields(&[
    ("path", true, Shape::FilledText),
    ("mode", true, Shape::OneOf(&["deny"])),
]);
pub(super) const HIDDEN_VARIABLE: Shape = Shape::Fields(&[
    ("name", true, Shape::FilledText),
    ("mode", true, Shape::OneOf(&["deny"])),
]);

const PLUGIN_OPTION: Shape =
    Shape::Either(&[Shape::Text, Shape::Number, Shape::Switch, Shape::Texts]);

const SETTINGS: &[(&str, Shape)] = &[
    ("advisorModel", Shape::FilledText),
    ("agentPushNotifEnabled", Shape::Switch),
    ("alwaysThinkingEnabled", Shape::Switch),
    ("apiKeyHelper", Shape::FilledText),
    (
        "attribution",
        Shape::Fields(&[
            ("commit", false, Shape::Text),
            ("pr", false, Shape::Text),
            ("sessionUrl", false, Shape::Switch),
        ]),
    ),
    ("autoCompactEnabled", Shape::Switch),
    ("autoConnectIde", Shape::Switch),
    ("autoInstallIdeExtension", Shape::Switch),
    ("autoMemoryDirectory", Shape::FilledText),
    ("autoMemoryEnabled", Shape::Switch),
    ("autoScrollEnabled", Shape::Switch),
    ("autoUpdatesChannel", Shape::OneOf(&["latest", "stable"])),
    ("availableModels", Shape::Texts),
    ("awaySummaryEnabled", Shape::Switch),
    ("awsAuthRefresh", Shape::FilledText),
    ("awsCredentialExport", Shape::FilledText),
    ("axScreenReader", Shape::Switch),
    ("claudeMdExcludes", Shape::Texts),
    ("cleanupPeriodDays", Shape::Whole(1)),
    ("companyAnnouncements", Shape::Texts),
    ("defaultShell", Shape::OneOf(&["bash", "powershell"])),
    ("diffTool", Shape::Any),
    ("disableBundledSkills", Shape::Switch),
    ("disableDeepLinkRegistration", Shape::OneOf(&["disable"])),
    ("disableWorkflows", Shape::Switch),
    ("editorMode", Shape::Any),
    ("effortLevel", Shape::Any),
    ("emojiCompletionEnabled", Shape::Switch),
    ("enableArtifact", Shape::Switch),
    (
        "enabledPlugins",
        Shape::Table(&Shape::Either(&[Shape::Switch, Shape::Texts])),
    ),
    ("env", Shape::Table(&Shape::Any)),
    ("externalEditorContext", Shape::Switch),
    ("extraKnownMarketplaces", Shape::Any),
    ("fallbackModel", Shape::Texts),
    ("fastMode", Shape::Switch),
    ("fastModePerSessionOptIn", Shape::Switch),
    ("feedbackSurveyRate", Shape::Share),
    ("fileCheckpointingEnabled", Shape::Switch),
    (
        "fileSuggestion",
        Shape::Fields(&[
            ("type", true, Shape::OneOf(&["command"])),
            ("command", true, Shape::FilledText),
        ]),
    ),
    ("footerLinksRegexes", Shape::Any),
    ("gcpAuthRefresh", Shape::FilledText),
    ("includeCoAuthoredBy", Shape::Switch),
    ("includeGitInstructions", Shape::Switch),
    ("inputNeededNotifEnabled", Shape::Switch),
    ("language", Shape::FilledText),
    ("minimumVersion", Shape::FilledText),
    ("model", Shape::FilledText),
    ("modelOverrides", Shape::Table(&Shape::FilledText)),
    ("otelHeadersHelper", Shape::FilledText),
    ("outputStyle", Shape::FilledText),
    ("permissionExplainerEnabled", Shape::Switch),
    ("plansDirectory", Shape::FilledText),
    (
        "pluginConfigs",
        Shape::Table(&Shape::Fields(&[
            (
                "mcpServers",
                false,
                Shape::Table(&Shape::Table(&PLUGIN_OPTION)),
            ),
            ("options", false, Shape::Table(&PLUGIN_OPTION)),
        ])),
    ),
    ("preferredNotifChannel", Shape::Any),
    ("prefersReducedMotion", Shape::Switch),
    ("processWrapper", Shape::FilledText),
    ("prUrlTemplate", Shape::FilledText),
    ("remoteControlAtStartup", Shape::Switch),
    ("respectGitignore", Shape::Switch),
    ("respondToBashCommands", Shape::Switch),
    ("showClearContextOnPlanAccept", Shape::Switch),
    ("showThinkingSummaries", Shape::Switch),
    ("showTurnDuration", Shape::Switch),
    ("skillListingBudgetFraction", Shape::SomeShare),
    ("skillListingMaxDescChars", Shape::Whole(1)),
    (
        "skillOverrides",
        Shape::Table(&Shape::OneOf(&[
            "name-only",
            "off",
            "on",
            "user-invocable-only",
        ])),
    ),
    ("skippedMarketplaces", Shape::Any),
    ("skippedPlugins", Shape::Any),
    ("spinnerTipsEnabled", Shape::Switch),
    ("spinnerTipsOverride", Shape::Any),
    (
        "spinnerVerbs",
        Shape::Fields(&[
            ("mode", true, Shape::OneOf(&["append", "replace"])),
            ("verbs", true, Shape::Texts),
        ]),
    ),
    (
        "statusLine",
        Shape::Fields(&[
            ("type", true, Shape::OneOf(&["command"])),
            ("command", true, Shape::FilledText),
            ("padding", false, Shape::Number),
            ("refreshInterval", false, Shape::Any),
            ("hideVimModeIndicator", false, Shape::Switch),
        ]),
    ),
    ("subagentStatusLine", Shape::Any),
    ("syntaxHighlightingDisabled", Shape::Switch),
    ("teammateDefaultModel", Shape::Any),
    ("teammateMode", Shape::Any),
    ("terminalProgressBarEnabled", Shape::Switch),
    ("theme", Shape::Any),
    ("tui", Shape::OneOf(&["default", "fullscreen"])),
    ("verbose", Shape::Switch),
    ("viewMode", Shape::Any),
    ("vimInsertModeRemaps", Shape::Any),
    (
        "voice",
        Shape::Fields(&[
            ("enabled", false, Shape::Switch),
            ("mode", false, Shape::OneOf(&["hold", "tap"])),
            ("autoSubmit", false, Shape::Switch),
        ]),
    ),
    ("voiceEnabled", Shape::Switch),
    ("wheelScrollAccelerationEnabled", Shape::Switch),
    ("workflowKeywordTriggerEnabled", Shape::Switch),
    (
        "workflowSizeGuideline",
        Shape::OneOf(&["large", "medium", "small", "unrestricted"]),
    ),
    (
        "worktree",
        Shape::Fields(&[
            ("sparsePaths", false, Shape::Texts),
            ("baseRef", false, Shape::OneOf(&["fresh", "head"])),
            ("bgIsolation", false, Shape::Any),
            ("symlinkDirectories", false, Shape::Texts),
        ]),
    ),
];
