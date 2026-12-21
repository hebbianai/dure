use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub(super) const MANIFEST: &str = "dure.environments.json";
const MAX_FILE_BYTES: usize = 64 * 1024;
const ALLOWED_MANIFEST_KEYS: [&str; 2] = ["schemaVersion", "environments"];
const ALLOWED_RECIPE_KEYS: [&str; 6] = ["id", "name", "create", "destroy", "suspend", "resume"];

/// A refused recipe manifest or script, carrying only machine-safe recipe
/// names and field paths (never recipe values or secrets) (#2267).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RecipeError {
    pub code: &'static str,
    pub recipe: Option<String>,
    pub field: Option<String>,
}

impl RecipeError {
    pub(super) fn code(code: &'static str) -> Self {
        Self {
            code,
            recipe: None,
            field: None,
        }
    }

    pub(super) fn field(code: &'static str, field: impl Into<String>) -> Self {
        Self {
            code,
            recipe: None,
            field: Some(field.into()),
        }
    }

    pub(super) fn recipe_field(
        code: &'static str,
        recipe: Option<String>,
        field: impl Into<String>,
    ) -> Self {
        Self {
            code,
            recipe,
            field: Some(field.into()),
        }
    }
}

impl From<&'static str> for RecipeError {
    fn from(code: &'static str) -> Self {
        Self::code(code)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct CapturedRecipe {
    pub id: String,
    pub name: String,
    pub digest: String,
    pub create: String,
    pub destroy: String,
    pub suspend: Option<String>,
    pub resume: Option<String>,
}

pub(super) fn project_root(path: &str) -> Result<PathBuf, &'static str> {
    let root = fs::canonicalize(path).map_err(|_| "environment_project_unavailable")?;
    if !Path::new(path).is_absolute() || !root.is_dir() {
        return Err("environment_project_invalid");
    }
    Ok(root)
}

fn safe_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 64
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
}

fn required_string<'a>(
    object: &'a serde_json::Map<String, Value>,
    key: &str,
    recipe: &Option<String>,
    prefix: &str,
) -> Result<&'a str, RecipeError> {
    object.get(key).and_then(Value::as_str).ok_or_else(|| {
        RecipeError::recipe_field(
            "environment_recipe_invalid",
            recipe.clone(),
            format!("{prefix}.{key}"),
        )
    })
}

fn optional_string<'a>(
    object: &'a serde_json::Map<String, Value>,
    key: &str,
    recipe: &Option<String>,
    prefix: &str,
) -> Result<Option<&'a str>, RecipeError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.as_str())),
        Some(_) => Err(RecipeError::recipe_field(
            "environment_recipe_invalid",
            recipe.clone(),
            format!("{prefix}.{key}"),
        )),
    }
}

pub(super) fn catalog(root: &Path) -> Result<Vec<CapturedRecipe>, RecipeError> {
    let path = root.join(MANIFEST);
    if !path
        .try_exists()
        .map_err(|_| RecipeError::code("environment_recipe_unavailable"))?
    {
        return Ok(Vec::new());
    }
    let source = read_file(root, MANIFEST).map_err(RecipeError::code)?;
    let parsed: Value = serde_json::from_str(&source)
        .map_err(|_| RecipeError::code("environment_recipe_invalid"))?;
    let manifest = parsed
        .as_object()
        .ok_or_else(|| RecipeError::code("environment_recipe_invalid"))?;
    if let Some(unknown) = manifest
        .keys()
        .find(|key| !ALLOWED_MANIFEST_KEYS.contains(&key.as_str()))
    {
        return Err(if safe_key(unknown) {
            RecipeError::field("environment_recipe_invalid", unknown.as_str())
        } else {
            RecipeError::code("environment_recipe_invalid")
        });
    }
    if manifest.get("schemaVersion").and_then(Value::as_u64) != Some(1) {
        return Err(RecipeError::field(
            "environment_recipe_invalid",
            "schemaVersion",
        ));
    }
    let environments = manifest
        .get("environments")
        .and_then(Value::as_array)
        .filter(|list| list.len() <= 32)
        .ok_or_else(|| RecipeError::field("environment_recipe_invalid", "environments"))?;
    let mut ids = BTreeSet::new();
    environments
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let indexed = format!("environments[{index}]");
            let object = entry
                .as_object()
                .ok_or_else(|| RecipeError::field("environment_recipe_invalid", &indexed))?;
            let valid_id = object
                .get("id")
                .and_then(Value::as_str)
                .filter(|value| token(value))
                .map(str::to_owned);
            let prefix = match &valid_id {
                Some(id) => format!("environments.{id}"),
                None => indexed,
            };
            if let Some(unknown) = object
                .keys()
                .find(|key| !ALLOWED_RECIPE_KEYS.contains(&key.as_str()))
            {
                let field = if safe_key(unknown) {
                    format!("{prefix}.{unknown}")
                } else {
                    prefix
                };
                return Err(RecipeError::recipe_field(
                    "environment_recipe_invalid",
                    valid_id,
                    field,
                ));
            }
            let Some(id) = valid_id else {
                return Err(RecipeError::recipe_field(
                    "environment_recipe_invalid",
                    None,
                    format!("{prefix}.id"),
                ));
            };
            if !ids.insert(id.clone()) {
                return Err(RecipeError::recipe_field(
                    "environment_recipe_invalid",
                    Some(id),
                    format!("{prefix}.id"),
                ));
            }
            let recipe_id = Some(id.clone());
            let name = required_string(object, "name", &recipe_id, &prefix)?;
            if !label(name) {
                return Err(RecipeError::recipe_field(
                    "environment_recipe_invalid",
                    recipe_id,
                    format!("{prefix}.name"),
                ));
            }
            let create = required_string(object, "create", &recipe_id, &prefix)?;
            let destroy = required_string(object, "destroy", &recipe_id, &prefix)?;
            let suspend = optional_string(object, "suspend", &recipe_id, &prefix)?;
            let resume = optional_string(object, "resume", &recipe_id, &prefix)?;
            if suspend.is_some() != resume.is_some() {
                let missing = if suspend.is_some() {
                    "resume"
                } else {
                    "suspend"
                };
                return Err(RecipeError::recipe_field(
                    "environment_recipe_invalid",
                    recipe_id,
                    format!("{prefix}.{missing}"),
                ));
            }
            let read = |field_name: &str, relative: &str| {
                read_file(root, relative).map_err(|code| {
                    RecipeError::recipe_field(
                        code,
                        recipe_id.clone(),
                        format!("{prefix}.{field_name}"),
                    )
                })
            };
            let mut captured = CapturedRecipe {
                id,
                name: name.to_owned(),
                digest: String::new(),
                create: read("create", create)?,
                destroy: read("destroy", destroy)?,
                suspend: suspend.map(|path| read("suspend", path)).transpose()?,
                resume: resume.map(|path| read("resume", path)).transpose()?,
            };
            if serde_json::to_vec(&captured)
                .map_err(|_| {
                    RecipeError::recipe_field(
                        "environment_recipe_invalid",
                        recipe_id.clone(),
                        &prefix,
                    )
                })?
                .len()
                > 256 * 1024
            {
                return Err(RecipeError::recipe_field(
                    "environment_recipe_too_large",
                    recipe_id,
                    prefix,
                ));
            }
            captured.digest = format!(
                "sha256:{:x}",
                Sha256::digest(serde_json::to_vec(&captured).map_err(|_| {
                    RecipeError::recipe_field(
                        "environment_recipe_invalid",
                        recipe_id.clone(),
                        &prefix,
                    )
                })?)
            );
            Ok(captured)
        })
        .collect()
}

fn read_file(root: &Path, relative: &str) -> Result<String, &'static str> {
    if Path::new(relative).is_absolute() || relative.is_empty() {
        return Err("environment_script_invalid");
    }
    let path =
        fs::canonicalize(root.join(relative)).map_err(|_| "environment_script_unavailable")?;
    if !path.starts_with(root) {
        return Err("environment_script_outside_project");
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
        .map_err(|_| "environment_script_unavailable")?;
    if !file
        .metadata()
        .map_err(|_| "environment_script_unavailable")?
        .is_file()
    {
        return Err("environment_script_invalid");
    }
    let mut source = String::new();
    std::io::Read::read_to_string(
        &mut std::io::Read::take(file, MAX_FILE_BYTES as u64 + 1),
        &mut source,
    )
    .map_err(|_| "environment_script_unavailable")?;
    if source.is_empty() || source.len() > MAX_FILE_BYTES || source.contains('\0') {
        return Err("environment_script_invalid");
    }
    Ok(source)
}

pub(super) fn token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 160
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
}

pub(super) fn label(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)
}
