use crate::shell_words;
use base64::Engine;
use dure_private_files::{
    check_file_names, create_unique_directory, create_unique_staging_directory,
    names::numbered_name, paste_root, PrivateFiles, MAX_BYTES as MAX_DROPPED_BYTES,
    MAX_FILES as MAX_DROPPED_FILES, MAX_FILE_NAME_BYTES,
};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const MAX_ENCODED_FILE_BYTES: usize = MAX_DROPPED_BYTES.div_ceil(3) * 4;
const PUBLISH_DIRECTORY_PREFIX: &str = ".dure-file-drop-";
const REMOTE_PUBLISH_DIRECTORY_PREFIX: &str = ".dure-file-drop.";
const REMOTE_DROP_DIRECTORY_PREFIX: &str = "dure-drop.";

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DroppedFilePayload {
    pub(crate) data_b64: String,
    pub(crate) file_name: String,
}

#[derive(Debug)]
struct DecodedDroppedFile {
    data: Vec<u8>,
    file_name: String,
}

fn decode_payloads(files: Vec<DroppedFilePayload>) -> Result<Vec<DecodedDroppedFile>, String> {
    decode_payloads_with_limits(files, MAX_DROPPED_FILES, MAX_DROPPED_BYTES)
}

fn decode_payload(file: DroppedFilePayload) -> Result<DecodedDroppedFile, String> {
    decode_payloads(vec![file])?
        .pop()
        .ok_or_else(|| "dropped_files_empty: at least one file is required".to_string())
}

fn decode_payloads_with_limits(
    files: Vec<DroppedFilePayload>,
    max_files: usize,
    max_bytes: usize,
) -> Result<Vec<DecodedDroppedFile>, String> {
    if files.is_empty() {
        return Err("dropped_files_empty: at least one file is required".to_string());
    }
    if files.len() > max_files {
        return Err(format!(
            "dropped_files_count_limit: at most {max_files} files are allowed"
        ));
    }

    let mut decoded = Vec::with_capacity(files.len());
    let mut total_bytes = 0usize;
    for file in files {
        if file.file_name.is_empty() || file.file_name.len() > MAX_FILE_NAME_BYTES {
            return Err("dropped_file_name_invalid: file name is empty or too long".to_string());
        }
        let encoded_limit = max_bytes.div_ceil(3) * 4;
        if file.data_b64.len() > encoded_limit || file.data_b64.len() > MAX_ENCODED_FILE_BYTES {
            return Err("dropped_file_size_limit: encoded file exceeds 50 MiB".to_string());
        }
        let data = base64::engine::general_purpose::STANDARD
            .decode(file.data_b64)
            .map_err(|_| "dropped_file_base64_invalid: invalid base64 data".to_string())?;
        if data.len() > max_bytes {
            return Err("dropped_file_size_limit: file exceeds 50 MiB".to_string());
        }
        total_bytes = total_bytes
            .checked_add(data.len())
            .ok_or_else(|| "dropped_files_total_limit: byte count overflow".to_string())?;
        if total_bytes > max_bytes {
            return Err("dropped_files_total_limit: files exceed 50 MiB combined".to_string());
        }
        decoded.push(DecodedDroppedFile {
            data,
            file_name: file.file_name,
        });
    }
    Ok(decoded)
}

fn create_owned_publish_directory(root: &Path) -> Result<PathBuf, String> {
    create_unique_staging_directory(root, PUBLISH_DIRECTORY_PREFIX)
}

fn publish_staging_file_create(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o644);
    }
    options.open(path)
}

/// Strips the Windows verbatim prefix (`\\?\C:\...` -> `C:\...`,
/// `\\?\UNC\server\share\...` -> `\\server\share\...`) that `fs::canonicalize`
/// produces on Windows, leaving other forms (such as `\\?\Volume{...}\...` or
/// Unix paths) untouched.
#[cfg_attr(not(windows), allow(dead_code))]
fn strip_windows_verbatim_prefix(path: &str) -> String {
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    if let Some(rest) = path.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'\\'
        {
            return rest.to_string();
        }
    }
    path.to_string()
}

fn format_saved_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    #[cfg(windows)]
    {
        strip_windows_verbatim_prefix(&raw)
    }
    #[cfg(not(windows))]
    {
        raw.into_owned()
    }
}

fn save_local_files(files: Vec<DecodedDroppedFile>) -> Result<Vec<String>, String> {
    let paths = PrivateFiles::for_a_paste()?.write_all(
        files
            .iter()
            .map(|file| (file.file_name.as_str(), file.data.as_slice())),
    )?;
    Ok(paths
        .into_iter()
        .map(|path| format_saved_path(&path))
        .collect())
}

fn validate_publish_file_names(files: &[DecodedDroppedFile]) -> Result<(), String> {
    check_file_names(files.iter().map(|file| file.file_name.as_str()))
}

#[cfg(unix)]
fn paths_refer_to_same_file(first: &Path, second: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (fs::metadata(first), fs::metadata(second)) {
        (Ok(first), Ok(second)) => first.dev() == second.dev() && first.ino() == second.ino(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn paths_refer_to_same_file(_first: &Path, _second: &Path) -> bool {
    false
}

fn rollback_published_links(published: &[(PathBuf, PathBuf)]) {
    for (staged, destination) in published.iter().rev() {
        if paths_refer_to_same_file(staged, destination) {
            let _ = fs::remove_file(destination);
        }
    }
}

fn save_files_to_existing_directory(
    directory: &Path,
    files: Vec<DecodedDroppedFile>,
) -> Result<Vec<String>, String> {
    validate_publish_file_names(&files)?;
    let directory = dunce::canonicalize(directory)
        .map_err(|error| format!("dropped_files_destination_invalid: {error}"))?;
    if !directory.is_dir() {
        return Err(
            "dropped_files_destination_invalid: destination is not a directory".to_string(),
        );
    }

    let staging = create_owned_publish_directory(&directory)?;
    let staged_paths: Vec<PathBuf> = (0..files.len())
        .map(|index| staging.join(index.to_string()))
        .collect();
    let destination_paths: Vec<PathBuf> = files
        .iter()
        .map(|file| directory.join(&file.file_name))
        .collect();

    let staged_result = staged_paths.iter().zip(files).try_for_each(|(path, file)| {
        let mut destination = publish_staging_file_create(path)
            .map_err(|error| format!("dropped_file_create_failed: {error}"))?;
        destination
            .write_all(&file.data)
            .map_err(|error| format!("dropped_file_write_failed: {error}"))?;
        destination
            .sync_all()
            .map_err(|error| format!("dropped_file_sync_failed: {error}"))
    });
    if let Err(error) = staged_result {
        let _ = fs::remove_dir_all(&staging);
        return Err(error);
    }

    for path in &destination_paths {
        if fs::symlink_metadata(path).is_ok() {
            let _ = fs::remove_dir_all(&staging);
            return Err(format!(
                "dropped_file_destination_exists: {}",
                path.file_name().unwrap_or_default().to_string_lossy()
            ));
        }
    }

    let mut published = Vec::with_capacity(staged_paths.len());
    for (staged, destination) in staged_paths.iter().zip(&destination_paths) {
        if let Err(error) = fs::hard_link(staged, destination) {
            rollback_published_links(&published);
            let _ = fs::remove_dir_all(&staging);
            return Err(format!("dropped_file_publish_failed: {error}"));
        }
        published.push((staged.clone(), destination.clone()));
    }

    // All destination links now exist. Cleanup is deliberately best-effort from
    // this point: reporting failure after publication would invite a retry that
    // can only collide with the files that were just added. The hidden staging
    // entries are hard links, so removing (or retaining) them cannot change the
    // destination bytes.
    let _ = fs::remove_dir_all(&staging);

    Ok(destination_paths
        .into_iter()
        .map(|path| format_saved_path(&path))
        .collect())
}

fn remote_publish_directory_command(destination: &str) -> String {
    format!(
        "set -eu\ncd {}\nresolved=$(pwd -P)\numask 077\nmktemp -d \"${{resolved%/}}/{REMOTE_PUBLISH_DIRECTORY_PREFIX}XXXXXX\"",
        shell_words::quote(destination)
    )
}

fn parse_remote_publish_directory(output: &str) -> Result<(String, String), String> {
    parse_remote_directory(output, REMOTE_PUBLISH_DIRECTORY_PREFIX)
}

/// Validates a remote `mktemp -d` result before any path built from it reaches
/// a shell. The name must carry the prefix we asked for and mktemp's exact
/// six-character suffix, so a compromised or confused remote cannot redirect
/// the upload — or a later `rm -rf` — at a directory we did not create.
fn parse_remote_directory(output: &str, prefix: &str) -> Result<(String, String), String> {
    let directory = output.trim();
    if !directory.starts_with('/') || directory.chars().any(|character| character.is_control()) {
        return Err("dropped_files_remote_directory_invalid: unsafe path".to_string());
    }
    let path = Path::new(directory);
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "dropped_files_remote_directory_invalid: missing name".to_string())?;
    let suffix = name
        .strip_prefix(prefix)
        .ok_or_else(|| "dropped_files_remote_directory_invalid: unexpected name".to_string())?;
    if suffix.len() != 6 || !suffix.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return Err("dropped_files_remote_directory_invalid: unsafe suffix".to_string());
    }
    let parent = path
        .parent()
        .and_then(|parent| parent.to_str())
        .filter(|parent| parent.starts_with('/'))
        .ok_or_else(|| "dropped_files_remote_directory_invalid: missing parent".to_string())?;
    Ok((directory.to_string(), parent.to_string()))
}

fn remote_publish_cleanup_command(directory: &str) -> Result<String, String> {
    parse_remote_publish_directory(directory)?;
    Ok(format!("rm -rf {}", shell_words::quote(directory)))
}

/// A private per-drop directory under the remote `TMPDIR`. Terminal drops name
/// no destination, so unlike a file-tree publish there is nothing to overwrite
/// and no staging/rename dance — `mktemp -d` under `umask 077` already gives an
/// empty directory only this user can read.
fn remote_drop_directory_command() -> String {
    format!(
        "set -eu\numask 077\nmktemp -d \"${{TMPDIR:-/tmp}}/{REMOTE_DROP_DIRECTORY_PREFIX}XXXXXX\"",
    )
}

fn remote_drop_cleanup_command(directory: &str) -> Result<String, String> {
    parse_remote_directory(directory, REMOTE_DROP_DIRECTORY_PREFIX)?;
    Ok(format!("rm -rf {}", shell_words::quote(directory)))
}

fn remote_publish_paths(
    directory: &str,
    parent: &str,
    files: &[DecodedDroppedFile],
) -> (Vec<String>, Vec<String>) {
    let staged = files
        .iter()
        .enumerate()
        .map(|(index, _)| format!("{directory}/{index}"))
        .collect();
    let destinations = files
        .iter()
        .map(|file| {
            if parent == "/" {
                format!("/{}", file.file_name)
            } else {
                format!("{parent}/{}", file.file_name)
            }
        })
        .collect();
    (staged, destinations)
}

fn remote_publish_command(directory: &str, staged: &[String], destinations: &[String]) -> String {
    let mut command = String::from("set -eu\ncleanup() {\n");
    for (staged, destination) in staged.iter().zip(destinations) {
        command.push_str(&format!(
            "  if [ -e {destination} ] && [ {destination} -ef {staged} ]; then rm -f {destination}; fi\n",
            destination = shell_words::quote(destination),
            staged = shell_words::quote(staged),
        ));
    }
    command.push_str(&format!(
        "  rm -rf {}\n}}\ntrap cleanup EXIT\n",
        shell_words::quote(directory)
    ));
    for destination in destinations {
        command.push_str(&format!(
            "if [ -e {destination} ] || [ -L {destination} ]; then printf '%s\\n' {message} >&2; exit 73; fi\n",
            destination = shell_words::quote(destination),
            message = shell_words::quote(&format!(
                "dropped_file_destination_exists: {}",
                Path::new(destination)
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
            )),
        ));
    }
    for (staged, destination) in staged.iter().zip(destinations) {
        command.push_str(&format!(
            "ln {staged} {destination}\n",
            staged = shell_words::quote(staged),
            destination = shell_words::quote(destination),
        ));
    }
    command.push_str(&format!(
        "trap - EXIT\nrm -rf {} || :",
        shell_words::quote(directory)
    ));
    command
}

#[tauri::command(async)]
pub(crate) fn save_temp_files(files: Vec<DroppedFilePayload>) -> Result<Vec<String>, String> {
    save_local_files(decode_payloads(files)?)
}

/// Files have already been staged on the pane's bound Host. Its local session
/// owner resolves any inner SSH hop; the desktop never interprets remote PIDs.
#[tauri::command(async)]
pub(crate) fn route_session_files(
    session_id: String,
    workspace_id: String,
    terminal_epoch: String,
    paths: Vec<String>,
    opts: Option<super::ssh::SshOptions>,
) -> Result<Vec<String>, String> {
    route_while(
        session_id,
        workspace_id,
        terminal_epoch,
        paths,
        opts,
        &|| Ok(()),
    )
}

/// [`route_session_files`], asking `go_on` right before the Host is told to hand the
/// files on, which may copy them to yet another machine.
fn route_while(
    session_id: String,
    workspace_id: String,
    terminal_epoch: String,
    paths: Vec<String>,
    opts: Option<super::ssh::SshOptions>,
    go_on: &dyn Fn() -> Result<(), String>,
) -> Result<Vec<String>, String> {
    if paths.is_empty()
        || paths.len() > MAX_DROPPED_FILES
        || paths
            .iter()
            .any(|path| path.len() > 4096 || path.chars().any(char::is_control))
    {
        return Err("session_file_paths_invalid".into());
    }
    if let Some(opts) = opts {
        if opts.host_key_fingerprints.is_empty() {
            return Err("session_file_host_untrusted".into());
        }
        let capabilities =
            super::ssh::exec_once(&opts, "exec \"$HOME/.local/bin/hmux\" --json capabilities")?;
        let supported = serde_json::from_str::<serde_json::Value>(&capabilities.stdout)
            .ok()
            .and_then(|value| {
                value
                    .get("capabilities")
                    .and_then(|value| value.as_array())
                    .cloned()
            })
            .is_some_and(|items| {
                items
                    .iter()
                    .any(|value| value.as_str() == Some(hmux_client::SESSION_FILE_ROUTE_CAPABILITY))
            });
        if capabilities.code != 0 || !supported {
            return Err("session_file_remote_update_required".into());
        }
        let command = format!(
            "exec \"$HOME/.local/bin/hmux\" --json session route-files {} --workspace {} --terminal-epoch {} --paths-json {}",
            shell_words::quote(&session_id), shell_words::quote(&workspace_id), shell_words::quote(&terminal_epoch),
            shell_words::quote(&serde_json::to_string(&paths).map_err(|e| e.to_string())?),
        );
        go_on()?;
        let budget = super::ssh::ExecBudget {
            timeout: std::time::Duration::from_secs(330),
            ..super::ssh::DEFAULT_BUDGET
        };
        let result = super::ssh::exec_once_within(&opts, &command, None, budget)?;
        if result.code != 0 {
            return Err(format!(
                "session_file_remote_route_failed: {}",
                result.stderr.trim()
            ));
        }
        return serde_json::from_str(&result.stdout)
            .map_err(|e| format!("session_file_remote_route_invalid: {e}"));
    }
    let catalog =
        hmux_client::LocalSessionCatalog::from_environment().map_err(|e| e.to_string())?;
    hmux_client::session_files::route_files(
        &catalog,
        &hmux_client::SessionSelector::new(session_id, Some(workspace_id)),
        &terminal_epoch,
        paths,
    )
}

#[tauri::command(async)]
pub(crate) fn save_files_to_directory(
    directory: String,
    files: Vec<DroppedFilePayload>,
) -> Result<Vec<String>, String> {
    save_files_to_existing_directory(Path::new(&directory), decode_payloads(files)?)
}

/// How the folder of a file from a conversation is named in the system's
/// temporary folder, where the app's file window reads it.
const RECEIVED_FOLDER_PREFIX: &str = "dure-received-";
/// How many names a file saved to Downloads tries: its own, then `name-2`...
const MOST_DOWNLOAD_NAMES: usize = 100;

/// Where a file from a conversation was put, and how the app's file window
/// shows that kind (`files::classify`).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReceivedFile {
    path: String,
    kind: &'static str,
}

/// Puts a file a conversation carries (#2651) where the person sees it, and
/// never where it runs. A kind the app's file window shows goes in a new
/// folder of its own in the system's temporary folder, under its own name,
/// readable only by this account (`0600`). Any other kind is saved to
/// Downloads under its name or the next free one, never over another file
/// and never executable (`0644`), marked as downloaded; the caller shows it
/// in its folder rather than open it.
#[tauri::command(async)]
pub(crate) fn save_received_file(file: DroppedFilePayload) -> Result<ReceivedFile, String> {
    let file = decode_payload(file)?;
    let kind = received_kind(&file);
    let path = if kind == "binary" {
        let downloads = dirs::download_dir().ok_or_else(|| {
            "dropped_files_destination_invalid: this account has no Downloads folder".to_string()
        })?;
        save_under_a_free_name(&downloads, file)?
    } else {
        save_for_viewing(&paste_root(), &file)?
    };
    Ok(ReceivedFile { path, kind })
}

/// Opens only the video this command just wrote. The page supplies neither
/// a path nor a program. A codec the webview cannot play may work here.
#[tauri::command(async)]
pub(crate) fn open_received_video(
    webview: tauri::Webview,
    file: DroppedFilePayload,
) -> Result<(), String> {
    crate::full_window::caller(&webview).ok_or("Only a full window can open a video")?;
    open_video_in(&paste_root(), file, |path| {
        tauri_plugin_opener::open_path(path, None::<&str>).map_err(|error| error.to_string())
    })
}

fn open_video_in(
    root: &Path,
    file: DroppedFilePayload,
    open: impl FnOnce(String) -> Result<(), String>,
) -> Result<(), String> {
    let file = decode_payload(file)?;
    if received_kind(&file) != "video" {
        return Err("The received file is not a video".into());
    }
    open(save_for_viewing(root, &file)?)
}

/// Puts a file a conversation carries where the share sheet can hand it on,
/// as [`save_received_file`] does one to view, whatever its kind.
#[tauri::command(async)]
pub(crate) fn save_received_copy(file: DroppedFilePayload) -> Result<String, String> {
    save_for_viewing(&paste_root(), &decode_payload(file)?)
}

/// How the file window would show `file`: by its name, as it shows any file,
/// except that bytes which don't read as text are no text, whatever the name
/// says (`report.xlsx` is no text file).
fn received_kind(file: &DecodedDroppedFile) -> &'static str {
    match crate::files::classify(&file.file_name).0 {
        "text" | "markdown" if !reads_as_text(&file.data) => "binary",
        kind => kind,
    }
}

/// Whether `data` begins as text: no NUL, and UTF-8 but for a character cut
/// where the look ends.
fn reads_as_text(data: &[u8]) -> bool {
    let head = &data[..data.len().min(8192)];
    !head.contains(&0)
        && match std::str::from_utf8(head) {
            Ok(_) => true,
            Err(error) => error.error_len().is_none(),
        }
}

/// Marks a file saved from a conversation as come from elsewhere, as a
/// browser marks a download, so the system checks a program in it before it
/// first runs. Best effort: a file the mark can't be put on is saved all the
/// same.
fn mark_as_downloaded(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let Ok(name) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
            return;
        };
        let seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let value = format!("0081;{seconds:08x};Dure;");
        // SAFETY: `name` and the attribute's name are NUL-terminated, and
        // `value` is passed with its length; all outlive the call.
        unsafe {
            libc::setxattr(
                name.as_ptr(),
                c"com.apple.quarantine".as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
                0,
            );
        }
    }
    #[cfg(windows)]
    {
        let mut stream = path.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        let _ = fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n");
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = path;
}

/// `file` alone in a new private folder under `root`, under its own name.
fn save_for_viewing(root: &Path, file: &DecodedDroppedFile) -> Result<String, String> {
    let folder = create_unique_directory(root, RECEIVED_FOLDER_PREFIX)?;
    let written = PrivateFiles::in_folder(&folder)
        .and_then(|files| files.write_all([(file.file_name.as_str(), file.data.as_slice())]));
    match written {
        Ok(mut paths) => paths
            .pop()
            .map(|path| {
                // The file window can hand it to another app ("Open in default app").
                mark_as_downloaded(&path);
                format_saved_path(&path)
            })
            .ok_or_else(|| "dropped_files_empty_result: no path was created".to_string()),
        Err(error) => {
            // Made for this file alone, and empty.
            let _ = fs::remove_dir(&folder);
            Err(error)
        }
    }
}

/// `file` in `folder` under its name or the next free one (`plan-2.zip`),
/// never over another file. The same bytes saved before under one of those
/// names are that file, not another copy.
fn save_under_a_free_name(folder: &Path, file: DecodedDroppedFile) -> Result<String, String> {
    let DecodedDroppedFile { data, file_name } = file;
    // Links resolved, as a save resolves them, so a file saved before is
    // named by the same path a new save gives back.
    let folder = dunce::canonicalize(folder)
        .map_err(|error| format!("dropped_files_destination_invalid: {error}"))?;
    let folder = folder.as_path();
    for n in 1..=MOST_DOWNLOAD_NAMES {
        let name = if n == 1 {
            file_name.clone()
        } else {
            numbered_name(&file_name, n)
        };
        let there = folder.join(&name);
        // A link is never followed: it counts as another file.
        let same = fs::symlink_metadata(&there)
            .is_ok_and(|meta| meta.is_file() && meta.len() == data.len() as u64)
            && fs::read(&there).is_ok_and(|kept| kept == data);
        if same {
            return Ok(format_saved_path(&there));
        }
        let one = DecodedDroppedFile {
            data: data.clone(),
            file_name: name,
        };
        match save_files_to_existing_directory(folder, vec![one]) {
            Ok(mut paths) => {
                let path = paths
                    .pop()
                    .ok_or_else(|| "dropped_files_empty_result: no path was created".to_string())?;
                mark_as_downloaded(Path::new(&path));
                return Ok(path);
            }
            Err(error) if error.starts_with("dropped_file_destination_exists") => continue,
            Err(error) => return Err(error),
        }
    }
    Err(format!("dropped_file_destination_exists: {file_name}"))
}

/// Saves a file a conversation carries at the path the person picked in the
/// save dialog (#3114), whole or not at all. The dialog has already asked
/// before replacing a file there, so one there is replaced. It is marked as
/// downloaded, as a file opened from a conversation is.
#[tauri::command(async)]
pub(crate) fn save_file_as(path: String, data_b64: String) -> Result<(), String> {
    let file_name = Path::new(&path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or_else(|| "dropped_files_destination_invalid: the path names no file".to_string())?;
    let file = decode_payload(DroppedFilePayload {
        data_b64,
        file_name,
    })?;
    crate::files::write_local_from(&path, file.data.as_slice(), mark_as_downloaded).map(|_| ())
}

/// [`save_file_as`] for a file on this computer: `source` is copied as it is,
/// so its kind, encoding and size do not matter. Saved onto itself, it stays
/// as it is.
#[tauri::command(async)]
pub(crate) fn copy_file_as(source: String, path: String) -> Result<(), String> {
    let unreadable = |error: std::io::Error| format!("{source}: {error}");
    let from = dunce::canonicalize(&source).map_err(unreadable)?;
    if !from.is_file() {
        return Err(format!("{source}: not a file"));
    }
    if dunce::canonicalize(&path).is_ok_and(|there| there == from) {
        return Ok(());
    }
    let from = fs::File::open(&from).map_err(unreadable)?;
    crate::files::write_local_from(&path, from, mark_as_downloaded).map(|_| ())
}

#[tauri::command(async)]
pub(crate) fn save_temp_file(data_b64: String, file_name: String) -> Result<String, String> {
    let mut paths = save_temp_files(vec![DroppedFilePayload {
        data_b64,
        file_name,
    }])?;
    paths
        .pop()
        .ok_or_else(|| "dropped_files_empty_result: no path was created".to_string())
}

#[tauri::command(async)]
pub(crate) fn ssh_upload_files_to_directory(
    opts: super::ssh::SshOptions,
    directory: String,
    files: Vec<DroppedFilePayload>,
) -> Result<Vec<String>, String> {
    let decoded = decode_payloads(files)?;
    validate_publish_file_names(&decoded)?;
    let created = super::ssh::exec_once(&opts, &remote_publish_directory_command(&directory))?;
    if created.code != 0 {
        return Err(format!(
            "dropped_files_remote_directory_create_failed: {}",
            created.stderr.trim()
        ));
    }
    let (staging, parent) = parse_remote_publish_directory(&created.stdout)?;
    let cleanup = remote_publish_cleanup_command(&staging)?;
    let (staged_paths, destination_paths) = remote_publish_paths(&staging, &parent, &decoded);

    for (path, file) in staged_paths.iter().zip(&decoded) {
        if let Err(error) =
            super::ssh::upload(&opts, path, &file.data, super::ssh::UploadCheck::Size)
        {
            let _ = super::ssh::exec_once(&opts, &cleanup);
            return Err(error);
        }
    }

    let published = super::ssh::exec_once(
        &opts,
        &remote_publish_command(&staging, &staged_paths, &destination_paths),
    )?;
    if published.code != 0 {
        let _ = super::ssh::exec_once(&opts, &cleanup);
        return Err(format!(
            "dropped_files_remote_publish_failed: {}",
            published.stderr.trim()
        ));
    }
    Ok(destination_paths)
}

/// Uploads terminal-dropped files to a fresh private directory on the remote
/// host and returns their absolute paths.
///
/// This is the remote half of a terminal file drop. The retired interactive
/// SSH session daemon used to own it; keying on connect options instead means
/// an hmux remote pane can use it without a live legacy session.
#[tauri::command(async)]
pub(crate) fn ssh_upload_files_to_temp_directory(
    opts: super::ssh::SshOptions,
    files: Vec<DroppedFilePayload>,
) -> Result<Vec<String>, String> {
    upload_to_temp_directory(&opts, &decode_payloads(files)?)
}

/// A file pasted on the phone into a session on a remote box whose Hmux
/// gateway predates pastes (#1779), handled as a paste into this app's own
/// terminal for that session is: uploaded to a fresh private directory on the
/// box, then routed to the session's process for `terminal_epoch`. A box
/// whose `hmux` cannot route files keeps it unrouted, where it was uploaded,
/// as before. `may_write` is asked right before each of the two.
pub(crate) fn paste_on_remote_box(
    opts: super::ssh::SshOptions,
    file_name: &str,
    data: Vec<u8>,
    session_id: &str,
    workspace_id: &str,
    terminal_epoch: &str,
    may_write: impl Fn() -> bool,
) -> Result<String, String> {
    let still_paired = || {
        may_write()
            .then_some(())
            .ok_or_else(|| "session_file_phone_removed".to_string())
    };
    let file = DecodedDroppedFile {
        data,
        file_name: file_name.to_string(),
    };
    let uploaded = upload_while(&opts, std::slice::from_ref(&file), &still_paired)?;
    let routed = route_while(
        session_id.to_string(),
        workspace_id.to_string(),
        terminal_epoch.to_string(),
        uploaded.clone(),
        Some(opts),
        &still_paired,
    );
    let paths = match routed {
        Err(error) if error.starts_with("session_file_remote_update_required") => uploaded,
        routed => routed?,
    };
    paths
        .into_iter()
        .next()
        .ok_or_else(|| "session_file_paths_invalid: the route gave no path".to_string())
}

/// Upload `decoded` to a fresh private directory on the remote host and answer
/// their absolute paths there.
fn upload_to_temp_directory(
    opts: &super::ssh::SshOptions,
    decoded: &[DecodedDroppedFile],
) -> Result<Vec<String>, String> {
    upload_while(opts, decoded, &|| Ok(()))
}

/// [`upload_to_temp_directory`], asking `go_on` before it connects and again before it
/// writes each file there.
fn upload_while(
    opts: &super::ssh::SshOptions,
    decoded: &[DecodedDroppedFile],
    go_on: &dyn Fn() -> Result<(), String>,
) -> Result<Vec<String>, String> {
    validate_publish_file_names(decoded)?;
    go_on()?;
    let created = super::ssh::exec_once(opts, &remote_drop_directory_command())?;
    if created.code != 0 {
        return Err(format!(
            "dropped_files_remote_directory_create_failed: {}",
            created.stderr.trim()
        ));
    }
    let (directory, _) = parse_remote_directory(&created.stdout, REMOTE_DROP_DIRECTORY_PREFIX)?;
    let cleanup = remote_drop_cleanup_command(&directory)?;
    let paths: Vec<String> = decoded
        .iter()
        .map(|file| format!("{directory}/{}", file.file_name))
        .collect();

    for (path, file) in paths.iter().zip(decoded) {
        let uploaded = go_on().and_then(|()| {
            super::ssh::upload(opts, path, &file.data, super::ssh::UploadCheck::Size)
        });
        if let Err(error) = uploaded {
            let _ = super::ssh::exec_once(opts, &cleanup);
            return Err(error);
        }
    }

    Ok(paths)
}

/// Quick-dispatch intent identifiers are filesystem path segments, so they
/// are restricted to a safe character set with no `.`/`/` — this rejects
/// traversal (`../x`) and empty values before the id ever reaches a path.
fn valid_intent_id(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}

/// Persists quick-dispatch attachments under `<app_root>/quick-dispatch/<intentId>/`
/// before the intent record is journaled, so the delivered prompt can reference
/// them by absolute path. Uses `app_home::app_root_resolution` (not `spawn_dir`'s
/// HOME-only derivation) so a `DURE_HOME` override is honored.
#[tauri::command(async)]
pub(crate) fn save_quick_dispatch_attachments(
    intent_id: String,
    files: Vec<DroppedFilePayload>,
) -> Result<Vec<String>, String> {
    if !valid_intent_id(&intent_id) {
        return Err("quick_dispatch_intent_id_invalid".to_string());
    }
    let (root, _) = crate::app_home::app_root_resolution()?;
    save_attachments(&root.join(QUICK_DISPATCH_FOLDER).join(&intent_id), files)
}

/// Persists chat-composer attachments under
/// `<app_root>/chat-attachments/<interactionSessionId>/` before the message
/// is sent, so the delivered text can reference them by absolute path — the
/// same file-reference contract quick dispatch uses (both provider CLIs read
/// image files by path). The id shares the intent-id character policy, which
/// rejects traversal before the value ever reaches a path.
#[tauri::command(async)]
pub(crate) fn save_chat_attachments(
    interaction_session_id: String,
    files: Vec<DroppedFilePayload>,
) -> Result<Vec<String>, String> {
    if !valid_intent_id(&interaction_session_id) {
        return Err("chat_attachment_session_id_invalid".to_string());
    }
    let (root, _) = crate::app_home::app_root_resolution()?;
    save_attachments(
        &root
            .join(CHAT_ATTACHMENTS_FOLDER)
            .join(&interaction_session_id),
        files,
    )
}

/// Where the app keeps the files a person attaches to a message: a composer's
/// (and the phone's pictures) and Quick dispatch's, under the app root.
const CHAT_ATTACHMENTS_FOLDER: &str = "chat-attachments";
const QUICK_DISPATCH_FOLDER: &str = "quick-dispatch";
/// Matches Recent Sessions' 30-day visibility window: attachment folders whose
/// files have not changed in 30 days are removed at startup; older messages
/// fall back to the existing "Image unavailable" notice.
const ATTACHMENT_RETENTION: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// Save a message's files in `folder`, a conversation's or a task's, private
/// to this account and under the person's own names: the delivered text
/// names them by path, and the conversation reads its thumbnails back from
/// there (`read_chat_attachment`).
fn save_attachments(folder: &Path, files: Vec<DroppedFilePayload>) -> Result<Vec<String>, String> {
    let files = decode_payloads(files)?;
    let paths = PrivateFiles::in_folder(folder)?.write_all(
        files
            .iter()
            .map(|file| (file.file_name.as_str(), file.data.as_slice())),
    )?;
    Ok(paths
        .into_iter()
        .map(|path| format_saved_path(&path))
        .collect())
}

/// Checks the app's attachment folders at each start, off the main thread
/// ([`tidy_attachment_folders_in`]).
pub(crate) fn tidy_attachment_folders() {
    let Ok((root, _)) = crate::app_home::app_root_resolution() else {
        return;
    };
    let spawned = std::thread::Builder::new()
        .name("attachment-folders".into())
        .spawn(move || tidy_attachment_folders_in(&root));
    if let Err(error) = spawned {
        eprintln!("[attachments] could not start the attachment folder check: {error}");
    }
}

/// Removes the attachment folders under the app root that are past
/// [`ATTACHMENT_RETENTION`]. Where files have modes, it first keeps the
/// folders private: the group and other bits of each folder and file this
/// account owns are cleared, walking by descriptor and never through a link
/// (`dure_private_files::tighten`), and partial files a stopped writer left
/// are removed. Says what it changed, and nothing when there was nothing to
/// change. A folder that is a link is left to its target, and said so.
fn tidy_attachment_folders_in(root: &Path) {
    for folder in [CHAT_ATTACHMENTS_FOLDER, QUICK_DISPATCH_FOLDER] {
        let path = root.join(folder);
        if fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_symlink()) {
            eprintln!("[attachments] {folder} is a link; its target is left as it is");
            continue;
        }
        #[cfg(unix)]
        {
            let tightened = dure_private_files::tighten(&path);
            if tightened != dure_private_files::Tightened::default() {
                eprintln!(
                    "[attachments] {folder}: made {} folders and {} files private; left {} files that have other links; removed {} partial files; {} could not be changed",
                    tightened.folders,
                    tightened.files,
                    tightened.linked_files,
                    tightened.reaped,
                    tightened.failed
                );
            }
        }
        let pruned = prune_expired_attachment_folders(&path, ATTACHMENT_RETENTION);
        if pruned > 0 {
            eprintln!("[attachments] {folder}: removed {pruned} expired attachment folders");
        }
    }
}

/// Removes flat, account-owned attachment subfolders directly inside `parent`
/// whose newest modification time is older than `max_age`. Never follows
/// symlinks on `parent`, its direct children, or files inside them, and never
/// descends into nested directories.
fn prune_expired_attachment_folders(parent: &Path, max_age: Duration) -> usize {
    prune_expired_attachment_folders_at(parent, max_age, SystemTime::now())
}

fn prune_expired_attachment_folders_at(
    parent: &Path,
    max_age: Duration,
    now: SystemTime,
) -> usize {
    let Some(cutoff) = now.checked_sub(max_age) else {
        return 0;
    };
    let Ok(parent_meta) = fs::symlink_metadata(parent) else {
        return 0;
    };
    if parent_meta.file_type().is_symlink() || !parent_meta.is_dir() {
        return 0;
    }
    let Ok(entries) = fs::read_dir(parent) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let folder = entry.path();
        if prune_single_attachment_folder(&folder, cutoff) {
            removed += 1;
        }
    }
    removed
}

fn prune_single_attachment_folder(folder: &Path, cutoff: SystemTime) -> bool {
    let Ok(meta) = fs::symlink_metadata(folder) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: reads this process's effective user id.
        if meta.uid() != unsafe { libc::geteuid() } {
            return false;
        }
    }
    let Ok(mut latest) = meta.modified() else {
        return false;
    };
    let Ok(children) = fs::read_dir(folder) else {
        return false;
    };
    let mut files_to_unlink = Vec::new();
    for child in children {
        let Ok(child) = child else {
            return false;
        };
        let child_path = child.path();
        let Ok(child_meta) = fs::symlink_metadata(&child_path) else {
            return false;
        };
        // Attachment folders written by `PrivateFiles` are flat. Refuse any
        // folder containing nested subdirectories rather than recursing.
        if child_meta.file_type().is_dir() {
            return false;
        }
        if !child_meta.file_type().is_symlink() {
            let Ok(modified) = child_meta.modified() else {
                return false;
            };
            if modified > latest {
                latest = modified;
            }
        }
        files_to_unlink.push(child_path);
    }
    if latest >= cutoff {
        return false;
    }
    for file in files_to_unlink {
        if fs::remove_file(&file).is_err() {
            return false;
        }
    }
    fs::remove_dir(folder).is_ok()
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChatAttachmentImage {
    mime: String,
    data_b64: String,
}

/// Reads back one saved chat attachment so the timeline can render the image
/// the delivered prompt references by path. The webview never gets raw
/// filesystem access: this resolves only inside `<app_root>/chat-attachments/`
/// (canonicalized, so symlinks and traversal cannot escape), only for image
/// extensions the composer saves, and only up to the drop size cap.
#[tauri::command(async)]
pub(crate) fn read_chat_attachment(path: String) -> Result<ChatAttachmentImage, String> {
    let (root, _) = crate::app_home::app_root_resolution()?;
    read_chat_attachment_under(&root.join("chat-attachments"), Path::new(&path))
}

fn read_chat_attachment_under(
    attachments_root: &Path,
    requested: &Path,
) -> Result<ChatAttachmentImage, String> {
    if !requested.is_absolute() {
        return Err("chat_attachment_path_invalid".to_string());
    }
    let mime = match requested
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| extension.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        _ => return Err("chat_attachment_not_an_image".to_string()),
    };
    let canonical_root = attachments_root
        .canonicalize()
        .map_err(|_| "chat_attachment_missing".to_string())?;
    let canonical = requested
        .canonicalize()
        .map_err(|_| "chat_attachment_missing".to_string())?;
    if !canonical.starts_with(&canonical_root) {
        return Err("chat_attachment_outside_root".to_string());
    }
    let metadata = fs::metadata(&canonical).map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.len() > MAX_DROPPED_BYTES as u64 {
        return Err("chat_attachment_unreadable".to_string());
    }
    let bytes = fs::read(&canonical).map_err(|e| e.to_string())?;
    Ok(ChatAttachmentImage {
        mime: mime.to_string(),
        data_b64: base64::engine::general_purpose::STANDARD.encode(bytes),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_environment::TestEnvironment;

    fn payload(name: &str, data: &[u8]) -> DroppedFilePayload {
        DroppedFilePayload {
            data_b64: base64::engine::general_purpose::STANDARD.encode(data),
            file_name: name.to_string(),
        }
    }

    #[test]
    fn rejects_count_and_combined_size_before_file_creation() {
        let six = (0..6)
            .map(|index| payload(&format!("{index}.txt"), b"x"))
            .collect();
        assert!(decode_payloads_with_limits(six, 5, 10)
            .unwrap_err()
            .starts_with("dropped_files_count_limit:"));

        let oversized = vec![payload("one", b"abc"), payload("two", b"de")];
        assert!(decode_payloads_with_limits(oversized, 5, 4)
            .unwrap_err()
            .starts_with("dropped_files_total_limit:"));
    }

    /// The mark a downloaded file carries on this system, if `path` has one.
    #[cfg(any(target_os = "macos", windows))]
    fn downloaded_mark(path: &Path) -> Option<String> {
        #[cfg(target_os = "macos")]
        {
            let read = std::process::Command::new("/usr/bin/xattr")
                .args(["-p", "com.apple.quarantine"])
                .arg(path)
                .output()
                .unwrap();
            read.status
                .success()
                .then(|| String::from_utf8(read.stdout).unwrap())
        }
        #[cfg(windows)]
        {
            let mut stream = path.as_os_str().to_owned();
            stream.push(":Zone.Identifier");
            fs::read_to_string(stream).ok()
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn save_file_as_marks_the_file_as_downloaded_also_when_it_replaces_one() {
        let root = tempfile::tempdir().unwrap();
        let expected = if cfg!(windows) { "ZoneId=3" } else { ";Dure;" };
        let picked = root.path().join("tool.command");
        let save = |bytes: &[u8]| {
            let file = payload("tool.command", bytes);
            save_file_as(picked.to_string_lossy().into_owned(), file.data_b64).unwrap();
            assert_eq!(fs::read(&picked).unwrap(), bytes);
            let mark = downloaded_mark(&picked).expect("a saved file has the mark");
            assert!(mark.contains(expected), "{mark}");
        };

        save(b"new");
        fs::remove_file(&picked).unwrap();
        fs::write(&picked, b"the person's own").unwrap();
        assert_eq!(downloaded_mark(&picked), None);
        save(b"replaced");

        // A replaced file's permissions stay, also ones that allow no change.
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::remove_file(&picked).unwrap();
            fs::write(&picked, b"read only").unwrap();
            fs::set_permissions(&picked, fs::Permissions::from_mode(0o444)).unwrap();
            save(b"replaced a read-only file");
            let mode = fs::metadata(&picked).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o444);
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn a_received_copy_is_marked_as_downloaded_and_a_file_the_person_drops_in_is_not() {
        let received = save_received_copy(payload("my tool.command", b"received")).unwrap();
        assert!(received.ends_with("my tool.command"));
        let dropped = save_temp_files(vec![payload("tool.command", b"dropped")]).unwrap();

        for (path, bytes, marked) in [
            (&received, b"received".as_slice(), true),
            (&dropped[0], b"dropped", false),
        ] {
            let path = Path::new(path);
            assert_eq!(fs::read(path).unwrap(), bytes);
            assert_eq!(downloaded_mark(path).is_some(), marked);
            fs::remove_file(path).unwrap();
            fs::remove_dir(path.parent().unwrap()).unwrap();
        }
    }

    #[test]
    fn copy_file_as_keeps_every_byte_and_leaves_a_file_saved_onto_itself() {
        let root = tempfile::tempdir().unwrap();
        let at = |name: &str| root.path().join(name).to_string_lossy().into_owned();
        // Not UTF-8, under a name the text reader takes for text.
        let bytes = b"PK\x03\x04\xff\xfe\x80\x00report";
        let source = at("report.xlsx");
        fs::write(&source, bytes).unwrap();
        fs::write(at("old.xlsx"), b"a longer file that was there before").unwrap();

        for target in ["new.xlsx", "old.xlsx"] {
            copy_file_as(source.clone(), at(target)).unwrap();
            assert_eq!(fs::read(at(target)).unwrap(), bytes);
            #[cfg(any(target_os = "macos", windows))]
            assert!(downloaded_mark(Path::new(&at(target))).is_some());
        }

        fs::create_dir(at("sub")).unwrap();
        for itself in [source.clone(), at("sub/../report.xlsx")] {
            copy_file_as(source.clone(), itself).unwrap();
        }
        assert_eq!(fs::read(&source).unwrap(), bytes);
        #[cfg(any(target_os = "macos", windows))]
        assert_eq!(downloaded_mark(Path::new(&source)), None);

        assert!(copy_file_as(at("missing.xlsx"), at("new.xlsx")).is_err());
        assert!(copy_file_as(at("sub"), at("new.xlsx")).is_err());
        assert_eq!(fs::read(at("new.xlsx")).unwrap(), bytes);
        let mut names: Vec<_> = fs::read_dir(root.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        assert_eq!(names, ["new.xlsx", "old.xlsx", "report.xlsx", "sub"]);
    }

    #[test]
    fn save_file_as_writes_the_same_bytes_and_replaces_a_file_there() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("board.png");
        fs::write(&path, b"older").unwrap();
        let bytes = [0x89, b'P', b'N', b'G', 0, 1, 2, 255];

        save_file_as(
            path.to_string_lossy().into_owned(),
            base64::engine::general_purpose::STANDARD.encode(bytes),
        )
        .unwrap();

        assert_eq!(fs::read(&path).unwrap(), bytes);
        let names: Vec<_> = fs::read_dir(root.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("board.png")]);
        let missing = root.path().join("missing/board.png");
        assert!(
            save_file_as(missing.to_string_lossy().into_owned(), "AA==".into())
                .unwrap_err()
                .contains("directory does not exist")
        );
    }

    #[test]
    fn rejects_invalid_base64_and_unbounded_file_names() {
        let invalid = DroppedFilePayload {
            data_b64: "%%%".to_string(),
            file_name: "a.txt".to_string(),
        };
        assert!(decode_payloads(vec![invalid])
            .unwrap_err()
            .starts_with("dropped_file_base64_invalid:"));

        let long_name = payload(&"a".repeat(MAX_FILE_NAME_BYTES + 1), b"x");
        assert!(decode_payloads(vec![long_name])
            .unwrap_err()
            .starts_with("dropped_file_name_invalid:"));
    }

    #[test]
    fn attachment_read_stays_inside_the_attachments_root() {
        let root = tempfile::tempdir().unwrap();
        let attachments = root.path().join("chat-attachments");
        fs::create_dir_all(attachments.join("session-1")).unwrap();
        fs::write(attachments.join("session-1/1-shot.png"), b"png-bytes").unwrap();
        fs::write(root.path().join("outside.png"), b"secret").unwrap();
        fs::write(attachments.join("session-1/notes.txt"), b"text").unwrap();

        let image =
            read_chat_attachment_under(&attachments, &attachments.join("session-1/1-shot.png"))
                .unwrap();
        assert_eq!(image.mime, "image/png");
        assert_eq!(
            image.data_b64,
            base64::engine::general_purpose::STANDARD.encode(b"png-bytes")
        );

        assert_eq!(
            read_chat_attachment_under(&attachments, &root.path().join("outside.png")).unwrap_err(),
            "chat_attachment_outside_root"
        );
        assert_eq!(
            read_chat_attachment_under(
                &attachments,
                &attachments.join("session-1/../../outside.png"),
            )
            .unwrap_err(),
            "chat_attachment_outside_root"
        );
        assert_eq!(
            read_chat_attachment_under(&attachments, &attachments.join("session-1/notes.txt"))
                .unwrap_err(),
            "chat_attachment_not_an_image"
        );
        assert_eq!(
            read_chat_attachment_under(&attachments, Path::new("relative.png")).unwrap_err(),
            "chat_attachment_path_invalid"
        );
    }

    #[test]
    fn publish_names_preserve_unicode_but_reject_paths_controls_and_duplicates() {
        let valid = vec![DecodedDroppedFile {
            data: vec![],
            file_name: "hello world-한글's.txt".to_string(),
        }];
        assert!(validate_publish_file_names(&valid).is_ok());

        for invalid in ["../secret", "nested/file", "line\nbreak"] {
            let files = vec![DecodedDroppedFile {
                data: vec![],
                file_name: invalid.to_string(),
            }];
            assert!(validate_publish_file_names(&files).is_err());
        }

        let duplicates = vec![
            DecodedDroppedFile {
                data: vec![],
                file_name: "same".to_string(),
            },
            DecodedDroppedFile {
                data: vec![],
                file_name: "same".to_string(),
            },
        ];
        assert!(validate_publish_file_names(&duplicates).is_err());
    }

    #[test]
    fn a_received_file_to_view_is_alone_in_a_private_folder_under_its_own_name() {
        let root = tempfile::tempdir().unwrap();
        let file = |data: &[u8]| DecodedDroppedFile {
            data: data.to_vec(),
            file_name: "report.md".to_string(),
        };
        let first = PathBuf::from(save_for_viewing(root.path(), &file(b"# one")).unwrap());
        let second = PathBuf::from(save_for_viewing(root.path(), &file(b"# two")).unwrap());
        assert_eq!(first.file_name().unwrap(), "report.md");
        assert_ne!(first.parent(), second.parent());
        assert_eq!(fs::read(&first).unwrap(), b"# one");
        assert_eq!(fs::read(&second).unwrap(), b"# two");
        assert!(first
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(RECEIVED_FOLDER_PREFIX));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&first), 0o600);
            assert_eq!(mode(first.parent().unwrap()), 0o700);
        }
        // A name the rules refuse leaves no folder behind.
        let refused = DecodedDroppedFile {
            data: b"x".to_vec(),
            file_name: "../x".to_string(),
        };
        assert!(save_for_viewing(root.path(), &refused).is_err());
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
    }

    #[test]
    fn the_default_player_gets_only_the_received_video_in_its_private_folder() {
        let root = tempfile::tempdir().unwrap();
        for name in ["clip.mp4.command", "clip.app", "clip", "../clip.mp4"] {
            assert!(open_video_in(root.path(), payload(name, b"clip"), |_| panic!()).is_err());
        }
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
        let mut opened = false;
        open_video_in(root.path(), payload("clip.mp4", b"clip"), |path| {
            let saved = Path::new(&path);
            assert_eq!(saved.file_name().unwrap(), "clip.mp4");
            assert!(saved
                .canonicalize()
                .unwrap()
                .starts_with(root.path().canonicalize().unwrap()));
            assert_eq!(fs::read(saved).unwrap(), b"clip");
            opened = true;
            Ok(())
        })
        .unwrap();
        assert!(opened);
    }

    #[test]
    fn a_received_file_is_text_only_when_its_bytes_read_as_text() {
        let file = |name: &str, data: &[u8]| DecodedDroppedFile {
            data: data.to_vec(),
            file_name: name.to_string(),
        };
        assert_eq!(
            received_kind(&file("notes.md", "# 한 줄".as_bytes())),
            "markdown"
        );
        assert_eq!(received_kind(&file("log.txt", b"ok\n")), "text");
        assert_eq!(
            received_kind(&file("report.xlsx", b"PK\x03\x04\x00\x00")),
            "binary"
        );
        assert_eq!(received_kind(&file("notes.md", b"\xff\xfe#")), "binary");
        assert_eq!(received_kind(&file("shot.png", b"\x89PNG")), "image");
        // A character cut where the look ends is still text.
        let mut long = "가".repeat(3000).into_bytes();
        long.truncate(8192 + 1);
        assert!(reads_as_text(&long));
    }

    #[test]
    fn a_received_file_to_keep_takes_the_next_free_name_and_never_runs() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("tool.zip"), b"mine").unwrap();
        let file = |data: &[u8]| DecodedDroppedFile {
            data: data.to_vec(),
            file_name: "tool.zip".to_string(),
        };
        let second = save_under_a_free_name(root.path(), file(b"theirs")).unwrap();
        let third = save_under_a_free_name(root.path(), file(b"again")).unwrap();
        assert!(second.ends_with("tool-2.zip"), "{second}");
        assert!(third.ends_with("tool-3.zip"), "{third}");
        // Opened again, the same bytes are the file saved before.
        assert_eq!(
            save_under_a_free_name(root.path(), file(b"theirs")).unwrap(),
            second
        );
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 3);
        assert_eq!(fs::read(root.path().join("tool.zip")).unwrap(), b"mine");
        assert_eq!(fs::read(&second).unwrap(), b"theirs");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&second).unwrap().permissions().mode();
            assert_eq!(mode & 0o111, 0, "{mode:o}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_received_file_saved_before_has_the_path_a_save_gives_through_a_link() {
        // macOS reaches its temporary folder, and a person may reach Downloads,
        // through a link.
        let root = tempfile::tempdir().unwrap();
        let real = root.path().join("real");
        fs::create_dir(&real).unwrap();
        let link = root.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let file = || DecodedDroppedFile {
            data: b"theirs".to_vec(),
            file_name: "tool.zip".to_string(),
        };
        let saved = save_under_a_free_name(&link, file()).unwrap();
        assert_eq!(saved, save_under_a_free_name(&link, file()).unwrap());
        assert_eq!(fs::read_dir(&real).unwrap().count(), 1);
    }

    #[test]
    fn local_publish_keeps_exact_names_and_never_overwrites() {
        let root = tempfile::tempdir().unwrap();
        let existing = root.path().join("existing.txt");
        fs::write(&existing, b"original").unwrap();
        let conflict = vec![DecodedDroppedFile {
            data: b"replacement".to_vec(),
            file_name: "existing.txt".to_string(),
        }];

        assert!(save_files_to_existing_directory(root.path(), conflict).is_err());
        assert_eq!(fs::read(&existing).unwrap(), b"original");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);

        let files = vec![
            DecodedDroppedFile {
                data: b"first".to_vec(),
                file_name: "hello world.txt".to_string(),
            },
            DecodedDroppedFile {
                data: b"second".to_vec(),
                file_name: "한글's.txt".to_string(),
            },
        ];
        let paths = save_files_to_existing_directory(root.path(), files).unwrap();
        assert_eq!(fs::read(&paths[0]).unwrap(), b"first");
        assert_eq!(fs::read(&paths[1]).unwrap(), b"second");
        assert!(fs::read_dir(root.path()).unwrap().all(|entry| !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(PUBLISH_DIRECTORY_PREFIX)));
    }

    #[test]
    fn remote_publish_directory_and_command_are_bounded_and_no_clobber() {
        let (directory, parent) =
            parse_remote_publish_directory("/srv/repo/.dure-file-drop.aB123z\n").unwrap();
        assert_eq!(parent, "/srv/repo");
        let files = vec![DecodedDroppedFile {
            data: vec![],
            file_name: "a file's.txt".to_string(),
        }];
        let (staged, destinations) = remote_publish_paths(&directory, &parent, &files);
        let command = remote_publish_command(&directory, &staged, &destinations);
        assert!(command.contains("dropped_file_destination_exists: a file"));
        assert!(command.contains("ln '/srv/repo/.dure-file-drop.aB123z/0'"));
        assert!(command.contains("-ef"));
        assert_eq!(
            remote_publish_cleanup_command(&directory).unwrap(),
            "rm -rf '/srv/repo/.dure-file-drop.aB123z'"
        );
        assert!(parse_remote_publish_directory("/tmp/not-owned.abcdef").is_err());

        let (root_staged, root_destinations) =
            remote_publish_paths("/.dure-file-drop.aB123z", "/", &files);
        assert_eq!(root_staged[0], "/.dure-file-drop.aB123z/0");
        assert_eq!(root_destinations[0], "/a file's.txt");
        assert!(remote_publish_command(&directory, &staged, &destinations)
            .ends_with("rm -rf '/srv/repo/.dure-file-drop.aB123z' || :"));
    }

    #[test]
    fn remote_drop_directory_is_private_per_drop_and_cleanup_stays_inside_it() {
        let command = remote_drop_directory_command();
        assert!(command.contains("umask 077"));
        assert!(command.contains("${TMPDIR:-/tmp}/dure-drop.XXXXXX"));

        let (directory, _) =
            parse_remote_directory("/tmp/dure-drop.aB123z\n", REMOTE_DROP_DIRECTORY_PREFIX)
                .unwrap();
        assert_eq!(directory, "/tmp/dure-drop.aB123z");
        assert_eq!(
            remote_drop_cleanup_command(&directory).unwrap(),
            "rm -rf '/tmp/dure-drop.aB123z'"
        );

        // A remote that answers with anything but our own mktemp result must not
        // become an upload target — or, worse, an `rm -rf` target.
        for hostile in [
            "/tmp/dure-drop.aB123",
            "/tmp/dure-drop.aB123zz",
            "/tmp/dure-drop.aB12-z",
            "/tmp/someone-elses-dir",
            "relative/dure-drop.aB123z",
            "/tmp/.dure-file-drop.aB123z",
        ] {
            assert!(
                parse_remote_directory(hostile, REMOTE_DROP_DIRECTORY_PREFIX).is_err(),
                "{hostile} must be rejected"
            );
            assert!(remote_drop_cleanup_command(hostile).is_err());
        }
    }

    #[test]
    fn quick_dispatch_intent_id_rejects_traversal_and_empty_but_accepts_generated_ids() {
        assert!(!valid_intent_id(""));
        assert!(!valid_intent_id("../x"));
        assert!(!valid_intent_id("a/b"));
        assert!(!valid_intent_id(&"a".repeat(65)));
        assert!(valid_intent_id(&"a".repeat(64)));
        assert!(valid_intent_id("qd_abcdef0123456789abcdef0123456789"));
    }

    #[test]
    fn save_quick_dispatch_attachments_honors_dure_home_override_and_round_trips() {
        let temporary = tempfile::tempdir().unwrap();
        let _environment = TestEnvironment::set([("DURE_HOME", temporary.path())]);

        let paths = save_quick_dispatch_attachments(
            "qd_test-intent".to_string(),
            vec![payload("note.txt", b"hello attachment")],
        )
        .unwrap();

        assert_eq!(paths.len(), 1);
        assert!(!paths[0].starts_with(r"\\?\"));
        let saved = Path::new(&paths[0]);
        // `DURE_HOME` is the override root directly (not `<override>/.dure`),
        // matching `app_root_resolution`'s `AppRootSource::EnvOverride` branch.
        // Canonicalize the expected prefix too: on macOS the tempdir root lives
        // under a `/var` -> `/private/var` symlink, and the destination path
        // returned by `save_attachments` is already canonical (with any Windows
        // verbatim prefix stripped).
        let expected_prefix = PathBuf::from(format_saved_path(
            &dunce::canonicalize(temporary.path())
                .unwrap()
                .join("quick-dispatch")
                .join("qd_test-intent"),
        ));
        assert!(saved.starts_with(&expected_prefix));
        assert_eq!(fs::read(saved).unwrap(), b"hello attachment");
    }

    /// A local session's files go through its own route on every system, so a
    /// session that cannot be checked gets no path of this computer.
    #[test]
    fn local_session_files_are_never_answered_unrouted() {
        let temporary = tempfile::tempdir().unwrap();
        let _environment =
            TestEnvironment::set([(hmux_client::DISCOVERY_ROOT_ENV, temporary.path())]);
        let picture = temporary.path().join("picture.png");

        let routed = route_session_files(
            "ended-session".into(),
            "workspace".into(),
            "terminal-epoch".into(),
            vec![picture.to_string_lossy().into_owned()],
            None,
        );

        assert!(routed.is_err(), "{routed:?}");
    }

    /// A conversation's attachments keep its folder and the person's names,
    /// private to this account; a name already there is never replaced, and
    /// the next file of that name gets a free one.
    #[test]
    fn chat_attachments_are_private_and_never_replace_one_another() {
        let temporary = tempfile::tempdir().unwrap();
        let _environment = TestEnvironment::set([("DURE_HOME", temporary.path())]);

        let first = save_chat_attachments(
            "conversation-1".to_string(),
            vec![payload("shot 1.png", b"one")],
        )
        .unwrap();
        let second = save_chat_attachments(
            "conversation-1".to_string(),
            vec![payload("notes.txt", b"two")],
        )
        .unwrap();
        let folder = dunce::canonicalize(temporary.path())
            .unwrap()
            .join("chat-attachments")
            .join("conversation-1");
        assert_eq!(first, [format_saved_path(&folder.join("shot 1.png"))]);
        assert_eq!(second, [format_saved_path(&folder.join("notes.txt"))]);
        assert!(!first[0].starts_with(r"\\?\"));
        let third = save_chat_attachments(
            "conversation-1".to_string(),
            vec![payload("shot 1.png", b"three")],
        )
        .unwrap();
        assert_eq!(third, [format_saved_path(&folder.join("shot 1-2.png"))]);
        assert_eq!(fs::read(folder.join("shot 1.png")).unwrap(), b"one");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(folder.parent().unwrap()), 0o700);
            assert_eq!(mode(&folder), 0o700);
            assert_eq!(mode(&folder.join("notes.txt")), 0o600);
        }
        // The conversation reads its thumbnails back from there.
        let image =
            read_chat_attachment_under(folder.parent().unwrap(), &folder.join("shot 1.png"))
                .unwrap();
        assert_eq!(image.mime, "image/png");
    }

    #[test]
    fn save_quick_dispatch_attachments_rejects_invalid_intent_id_before_touching_disk() {
        let temporary = tempfile::tempdir().unwrap();
        let _environment = TestEnvironment::set([("DURE_HOME", temporary.path())]);

        let error = save_quick_dispatch_attachments(
            "../escape".to_string(),
            vec![payload("note.txt", b"x")],
        )
        .unwrap_err();
        assert_eq!(error, "quick_dispatch_intent_id_invalid");
        assert!(!temporary.path().join("quick-dispatch").exists());
    }

    fn set_mtime(path: &Path, time: SystemTime) {
        let mut how = OpenOptions::new();
        // Windows changes a time only through a handle that may write, and
        // opens a folder only with backup semantics.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
            how.write(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
        }
        #[cfg(not(windows))]
        how.read(true);
        let file = how.open(path).unwrap();
        file.set_modified(time).unwrap();
    }

    #[test]
    fn the_startup_check_removes_expired_folders_of_messages_and_tasks() {
        let root = tempfile::tempdir().unwrap();
        let expired = SystemTime::now() - ATTACHMENT_RETENTION - Duration::from_secs(60 * 60);
        let folders = [CHAT_ATTACHMENTS_FOLDER, QUICK_DISPATCH_FOLDER].map(|kind| {
            let kind = root.path().join(kind);
            for name in ["old", "new"] {
                save_attachments(&kind.join(name), vec![payload("shot.png", b"bytes")]).unwrap();
            }
            set_mtime(&kind.join("old/shot.png"), expired);
            set_mtime(&kind.join("old"), expired);
            kind
        });

        tidy_attachment_folders_in(root.path());

        for kind in folders {
            assert!(!kind.join("old").exists());
            assert_eq!(fs::read(kind.join("new/shot.png")).unwrap(), b"bytes");
        }
    }

    #[test]
    fn prunes_only_expired_flat_attachment_folders_without_following_links() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("chat-attachments");
        fs::create_dir(&root).unwrap();

        let now = SystemTime::now();
        let old_time = now - Duration::from_secs(40 * 24 * 60 * 60);
        let recent_time = now - Duration::from_secs(2 * 24 * 60 * 60);
        let retention = Duration::from_secs(30 * 24 * 60 * 60);

        // Expired flat folder: removed.
        let expired = root.join("native-old-1");
        fs::create_dir(&expired).unwrap();
        let expired_file = expired.join("shot.png");
        fs::write(&expired_file, b"old").unwrap();
        set_mtime(&expired_file, old_time);
        set_mtime(&expired, old_time);

        // Old folder with a recent file inside (reused conversation folder): kept.
        let reused = root.join("interaction-active");
        fs::create_dir(&reused).unwrap();
        let reused_file = reused.join("latest.png");
        fs::write(&reused_file, b"fresh").unwrap();
        set_mtime(&reused_file, recent_time);
        set_mtime(&reused, old_time);

        // Nested directory inside an old folder: never recursively removed.
        let nested = root.join("native-nested");
        fs::create_dir_all(nested.join("sub")).unwrap();
        fs::write(nested.join("sub/keep.txt"), b"keep").unwrap();
        set_mtime(&nested, old_time);

        // Outside targets protected from symlinks.
        let outside_dir = temporary.path().join("outside-dir");
        fs::create_dir(&outside_dir).unwrap();
        let outside_file = outside_dir.join("secret.txt");
        fs::write(&outside_file, b"stay").unwrap();
        set_mtime(&outside_file, old_time);
        set_mtime(&outside_dir, old_time);

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            // Symlink subfolder pointing outside: never followed or removed.
            symlink(&outside_dir, root.join("native-link-dir")).unwrap();
            // Symlink file inside an expired folder: link unlinked, target untouched.
            let linked_expired = root.join("phone-old-link");
            fs::create_dir(&linked_expired).unwrap();
            symlink(&outside_file, linked_expired.join("0-image.png")).unwrap();
            set_mtime(&linked_expired, old_time);

            // Symlinked parent root: refused completely.
            let linked_root = temporary.path().join("linked-attachments");
            symlink(&outside_dir, &linked_root).unwrap();
            assert_eq!(
                prune_expired_attachment_folders_at(&linked_root, retention, now),
                0
            );
            assert_eq!(fs::read(&outside_file).unwrap(), b"stay");

            assert_eq!(
                prune_expired_attachment_folders_at(&root, retention, now),
                2
            );
            assert!(!expired.exists());
            assert!(!linked_expired.exists());
            assert!(root.join("native-link-dir").is_symlink());
            assert_eq!(fs::read(&outside_file).unwrap(), b"stay");
        }

        #[cfg(not(unix))]
        {
            assert_eq!(
                prune_expired_attachment_folders_at(&root, retention, now),
                1
            );
            assert!(!expired.exists());
        }

        assert!(reused_file.exists());
        assert_eq!(fs::read(nested.join("sub/keep.txt")).unwrap(), b"keep");
    }

    #[test]
    fn strip_windows_verbatim_prefix_normalizes_drive_and_unc_paths() {
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\C:\Users\me\.dure\chat-attachments\s1\shot.png"),
            r"C:\Users\me\.dure\chat-attachments\s1\shot.png"
        );
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\d:\work\image.png"),
            r"d:\work\image.png"
        );
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\UNC\server\share\.dure\shot.png"),
            r"\\server\share\.dure\shot.png"
        );
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\Volume{0a1b2c3d}\.dure\shot.png"),
            r"\\?\Volume{0a1b2c3d}\.dure\shot.png"
        );
        assert_eq!(
            strip_windows_verbatim_prefix(r"C:\Users\me\shot.png"),
            r"C:\Users\me\shot.png"
        );
        assert_eq!(
            strip_windows_verbatim_prefix("/home/me/.dure/shot.png"),
            "/home/me/.dure/shot.png"
        );
    }
}
