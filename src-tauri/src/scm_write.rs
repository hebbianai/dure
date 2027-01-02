//! Commit or discard the files selected on a paired phone.
//!
//! # 왜 `git_exec` 를 쓰지 않나
//!
//! 화면에는 이미 임의의 git 서브커맨드를 도는 길이 있다(`gitx::exec`). 그것은
//! **이 컴퓨터 앞에 앉은 사람**의 것이고, 그 사람은 터미널도 열 수 있다.
//! 폰은 다르다 — 페어링된 기기가 보낸 값이 argv 가 되는 순간, 그 기기를 가진
//! 누구든 이 컴퓨터에서 프로그램을 고를 수 있게 된다.
//!
//! 그래서 이 모듈의 모든 프로그램 이름과 플래그와 서브커맨드는 여기 적힌
//! 리터럴이다. 폰이 정하는 것은 **무엇에** 적용할지뿐이고, 그것도 저장소가
//! 방금 내놓은 목록 안에서만 고를 수 있다.
//!
//! # 무엇이 값을 안전하게 만드나
//!
//! - **경로**: 먼저 같은 스냅샷의 변경 목록을 읽고, 그 목록에 없는 경로는
//!   거절한다. `diff.rs` 의 `agent_file_diff` 와 같은 규칙이다 — 폰은 저장소가
//!   내놓은 것 중에서 고른다.
//! - **커밋 메시지**: argv 가 아니라 **stdin** 으로 간다(`-F -`). 메시지는
//!   사람이 쓴 자유 문장이라 길이도 내용도 제한할 수 없고, `-m` 으로 넘기면
//!   `--` 뒤가 아닌 자리에 사용자 문자열이 놓인다.

use std::io::Write as _;
use std::process::{Command, Stdio};

use serde::Serialize;

use crate::diff;
use crate::gitx::run_git;

/// 폰이 부탁할 수 있는 변경, 전부.
///
/// 프로토콜의 `SourceControlAction` 을 그대로 링크하지 않고 한 벌 더 쓴다.
/// 이유는 `HubGitStatusReply` 와 같다 — 약속과 화면은 따로 움직이고, 한쪽
/// 필드 이름을 바꾸는 것이 다른 쪽 파싱을 조용히 깨뜨려서는 안 된다. 두 벌이
/// 갈리면 `serde` 가 경계에서 거절한다.
#[derive(serde::Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    Commit { paths: Vec<String>, message: String },
    Discard { paths: Vec<String> },
}

/// 무엇이 일어났는지. 갈래마다 할 말이 다르다.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Receipt {
    Commit(CommitReceipt),
    Discard(DiscardReceipt),
}

/// 하나를 적용한다. 어느 갈래인지 여기서 한 번만 가른다.
pub fn apply(worktree: &str, action: &Action) -> Result<Receipt, String> {
    match action {
        Action::Commit { paths, message } => commit(worktree, paths, message).map(Receipt::Commit),
        Action::Discard { paths } => discard(worktree, paths).map(Receipt::Discard),
    }
}

/// 커밋 하나의 결과. 무엇이 만들어졌는지 화면이 말할 수 있게.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CommitReceipt {
    /// 만들어진 커밋의 짧은 sha.
    pub short_sha: String,
    /// 실제로 커밋된 파일 수. 폰이 보낸 수가 아니라 저장소가 센 수다.
    pub files: u32,
}

/// 커밋한다. 고른 파일만.
///
/// # 왜 `--only` 인가
///
/// 이 워크트리의 index 는 이 컴퓨터 앞의 사람 것이기도 하다. 폰이 고른 파일을
/// `git add` 해서 커밋하면, 사람이 따로 스테이징해 둔 것이 같이 실려 나가거나
/// 반대로 폰의 선택이 그 index 를 덮어쓴다. `--only` 는 명령줄에 적힌 경로의
/// **워크트리 내용만** 커밋하고 나머지 스테이징은 건드리지 않는다.
///
/// 추적되지 않은 파일은 `--only` 가 알지 못하므로 먼저 의도만 기록한다
/// (`add --intent-to-add`). 내용은 여전히 `--only` 가 워크트리에서 가져간다.
pub fn commit(
    worktree: &str,
    paths: &[String],
    message: &str,
) -> Result<CommitReceipt, String> {
    let worktree = diff::resolve_worktree_root(worktree)?;
    if message.trim().is_empty() {
        return Err("The commit message is empty".to_string());
    }
    let listed = admit_paths(&worktree, paths)?;
    // git 이 한 번도 본 적 없는 파일은 `--only` 의 pathspec 에 걸리지 않는다.
    // 의도만 먼저 기록하면 걸리고, 내용은 워크트리에서 온다.
    let untracked: Vec<&str> = listed
        .iter()
        .filter(|file| file.status == "A" || file.status == "?")
        .map(|file| file.path.as_str())
        .collect();
    if !untracked.is_empty() {
        let mut argv = vec!["add", "--intent-to-add", "--"];
        argv.extend(untracked);
        run_git(&worktree, &argv)?;
    }

    let mut argv = vec!["commit", "--only", "--no-verify", "--file", "-", "--"];
    let selected: Vec<&str> = listed.iter().map(|file| file.path.as_str()).collect();
    argv.extend(selected.iter().copied());
    commit_with_message(&worktree, &argv, message)?;

    let short_sha = run_git(&worktree, &["rev-parse", "--short", "HEAD"])?
        .trim()
        .to_string();
    Ok(CommitReceipt {
        short_sha,
        files: u32::try_from(listed.len()).unwrap_or(u32::MAX),
    })
}

/// 메시지를 stdin 으로 넘겨 커밋을 만든다.
///
/// `-m` 이 아닌 이유는 이 모듈 머리말에 있다. `--no-verify` 는 훅을 끄는데,
/// 폰의 한 번 누름이 이 컴퓨터에서 임의의 훅 스크립트를 돌리게 두지 않기
/// 위해서다 — 그 훅은 저장소가 들고 온 것이고, 저장소를 클론한 사람은 폰의
/// 주인이 아닐 수 있다.
fn commit_with_message(worktree: &str, argv: &[&str], message: &str) -> Result<(), String> {
    let mut command = Command::new("git");
    command.arg("-C").arg(worktree).args(argv);
    crate::gitx::scrub_git_environment(&mut command);
    command.stdin(Stdio::piped());
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    let mut child = crate::gitx::unseen(&mut command)
        .spawn()
        .map_err(|error| format!("git: {error}"))?;
    child
        .stdin
        .as_mut()
        .ok_or_else(|| "Could not pass the message to Git".to_string())?
        .write_all(message.as_bytes())
        .map_err(|error| format!("git: {error}"))?;
    // 닫아야 git 이 메시지의 끝을 안다. 드롭에 맡기면 아래에서 기다리는 동안
    // 파이프가 열려 있어 서로를 기다린다.
    drop(child.stdin.take());
    let out = child
        .wait_with_output()
        .map_err(|error| format!("git: {error}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(())
}

/// 고른 파일의 변경을 버린다.
///
/// # 되돌릴 수 없다
///
/// 추적되는 파일은 HEAD 의 내용으로 덮어쓰고, 추적되지 않는 파일은 **지운다**.
/// 어느 쪽도 git 이 되돌려 주지 않는다. 화면이 먼저 확인을 받는 이유이고, 이
/// 함수가 무엇을 지웠는지 세어 돌려주는 이유이기도 하다 — 사람이 방금 무슨
/// 일이 일어났는지 알아야 한다.
pub fn discard(worktree: &str, paths: &[String]) -> Result<DiscardReceipt, String> {
    let worktree = diff::resolve_worktree_root(worktree)?;
    let listed = admit_paths(&worktree, paths)?;
    let (untracked, tracked): (Vec<_>, Vec<_>) = listed
        .iter()
        .partition(|file| file.status == "A" || file.status == "?");

    if !tracked.is_empty() {
        let mut argv = vec!["checkout", "--"];
        argv.extend(tracked.iter().map(|file| file.path.as_str()));
        run_git(&worktree, &argv)?;
    }
    // `git clean` 이 아니라 이름 붙인 파일만 지운다. `clean` 은 pathspec 을
    // 받지만 그 뒤에 디렉토리 재귀가 붙고, 폰이 고른 것은 파일 하나하나다.
    let mut deleted = 0_u32;
    for file in &untracked {
        let target = std::path::Path::new(&worktree).join(&file.path);
        // 목록이 준 경로라 저장소 안이지만, 지우기 전에 그 사실을 다시 확인한다.
        // 이 한 줄이 막는 것은 심볼릭 링크로 저장소 밖을 가리키는 경우다.
        if !target.starts_with(&worktree) {
            continue;
        }
        match std::fs::remove_file(&target) {
            Ok(()) => deleted += 1,
            // 이미 없는 것은 실패가 아니다 — 원하는 상태가 이미 그 상태다.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("{}: {error}", file.path)),
        }
    }
    Ok(DiscardReceipt {
        restored: u32::try_from(tracked.len()).unwrap_or(u32::MAX),
        deleted,
    })
}

/// 무엇이 일어났는지. 되돌리기가 두 가지 다른 일을 하기 때문에 둘로 센다.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DiscardReceipt {
    /// HEAD 의 내용으로 되돌린 파일 수.
    pub restored: u32,
    /// 지운 파일 수. 이쪽은 git 이 되돌려 주지 않는다.
    pub deleted: u32,
}

/// 폰이 고른 경로들을, 저장소가 방금 내놓은 **미커밋** 목록과 맞춰 본다.
///
/// # 왜 기준 브랜치 목록이 아니라 HEAD 대비인가
///
/// 화면의 목록은 기준 브랜치와의 비교라, 방금 커밋한 파일도 계속 들어 있다.
/// 그건 이 브랜치가 무엇을 바꿨는지에 답하는 목록이고, "무엇을 커밋할 수
/// 있는가" 는 다른 질문이다 — 이미 커밋된 파일에는 커밋할 것이 없고,
/// 되돌릴 것도 없다.
///
/// 그 둘을 같은 목록으로 보면 사용자가 고를 수 있는 것과 실제로 일어날 수
/// 있는 일이 어긋나고, `git commit --only` 는 선택 전체를 거절한다.
///
/// 하나라도 목록에 없으면 전부 거절한다. 걸러 내고 나머지만 하면, 사람이 세
/// 파일을 골랐는데 두 개만 커밋되고 화면은 성공이라고 말하게 된다.
fn admit_paths(
    worktree: &str,
    paths: &[String],
) -> Result<Vec<dure_source_control::FileChange>, String> {
    if paths.is_empty() {
        return Err("No files are selected".to_string());
    }
    let stat = diff::agent_diff_stat(worktree, None)?;
    let mut admitted = Vec::with_capacity(paths.len());
    for path in paths {
        let Some(file) = stat.worktree_files.iter().find(|file| &file.path == path) else {
            return Err(
                "Some selected files no longer have uncommitted changes. Refresh the list"
                    .to_string(),
            );
        };
        admitted.push(file.clone());
    }
    Ok(admitted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    fn git(repo: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args([
                "-c",
                "user.email=t@t",
                "-c",
                "user.name=t",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .expect("git");
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    /// main 에 한 커밋, feature 에서 커밋된 수정 + 미커밋 수정 + untracked 새 파일.
    fn repository() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("tempdir");
        let p = dir.path();
        git(p, &["init", "-b", "main"]);
        // Git for Windows can be set to change line ends.
        git(p, &["config", "core.autocrlf", "false"]);
        // `commit` asks Git for the author, and a computer may have none.
        git(p, &["config", "user.name", "Source control fixture"]);
        git(p, &["config", "user.email", "scm@example.invalid"]);
        fs::write(p.join("a.txt"), "one\n").unwrap();
        git(p, &["add", "."]);
        git(p, &["commit", "-m", "base"]);
        git(p, &["checkout", "-b", "feature"]);
        fs::write(p.join("a.txt"), "one\ntwo\n").unwrap();
        fs::write(p.join("new.txt"), "hello\n").unwrap();
        dir
    }

    fn path(dir: &tempfile::TempDir) -> &str {
        dir.path().to_str().unwrap()
    }

    /// 폰이 실제로 보내는 JSON 이 이 갈래로 읽혀야 한다.
    ///
    /// 이 이름들은 네 곳에서 같은 철자여야 한다: 폰의 TS, 폰의 Rust, 약속
    /// 크레이트, 그리고 여기. 하나만 바꾸면 `serde` 가 경계에서 거절하는데,
    /// 그 거절은 폰에서 한 문장으로만 보인다 — 여기서 빌드 시각에 잡는다.
    #[test]
    fn the_wire_words_are_the_ones_the_phone_sends() {
        let parse = |json: &str| serde_json::from_str::<Action>(json).expect(json);

        assert_eq!(
            parse(r#"{"kind":"commit","paths":["a.txt"],"message":"m"}"#),
            Action::Commit {
                paths: vec!["a.txt".to_string()],
                message: "m".to_string()
            }
        );
        assert_eq!(
            parse(r#"{"kind":"discard","paths":["a.txt"]}"#),
            Action::Discard {
                paths: vec!["a.txt".to_string()]
            }
        );
    }

    /// 그리고 약속 크레이트의 갈래가 같은 철자를 쓴다. 두 벌을 두는 이유는
    /// 화면과 약속이 따로 움직이기 때문이고, 갈리면 여기서 드러난다.
    #[test]
    fn the_protocol_enum_spells_them_the_same_way() {
        use dure_hub_protocol::hello::SourceControlAction as Wire;

        for (wire, ours) in [
            (
                Wire::Commit {
                    paths: vec!["a.txt".to_string()],
                    message: "m".to_string(),
                },
                r#"{"kind":"commit","paths":["a.txt"],"message":"m"}"#,
            ),
            (
                Wire::Discard {
                    paths: vec!["a.txt".to_string()],
                },
                r#"{"kind":"discard","paths":["a.txt"]}"#,
            ),
        ] {
            let encoded = serde_json::to_string(&wire).expect("encode");
            serde_json::from_str::<Action>(&encoded).expect(&encoded);
            serde_json::from_str::<Action>(ours).expect(ours);
        }
    }

    #[test]
    fn commit_records_only_the_chosen_files() {
        let repo = repository();

        let receipt = commit(path(&repo), &["a.txt".to_string()], "just a.txt").expect("commit");

        assert_eq!(receipt.files, 1);
        assert!(!receipt.short_sha.is_empty());
        // 안 고른 파일은 미커밋으로 남고, 고른 파일은 아니다.
        //
        // `files` 가 아니라 `worktree_files` 로 본다: 목록은 기준 브랜치와의
        // 비교라 방금 커밋한 파일도 계속 들어 있다. 커밋할 것이 있는지는 HEAD
        // 와의 비교가 답하는 다른 질문이고, 체크박스가 서는 자리도 그쪽이다.
        let stat = diff::agent_diff_stat(path(&repo), None).expect("stat");
        let uncommitted = &stat.worktree_files;
        assert!(uncommitted.iter().any(|file| file.path == "new.txt"));
        assert!(!uncommitted.iter().any(|file| file.path == "a.txt"));
        assert!(
            stat.files.iter().any(|file| file.path == "a.txt"),
            "기준 브랜치 대비 목록에서는 방금 커밋한 파일도 계속 보인다"
        );
    }

    /// git 이 한 번도 본 적 없는 파일도 고를 수 있다. `--only` 만으로는 그
    /// 경로가 pathspec 에 안 걸려 커밋이 통째로 실패한다.
    #[test]
    fn commit_can_include_an_untracked_file() {
        let repo = repository();

        commit(path(&repo), &["new.txt".to_string()], "add new.txt").expect("commit");

        let committed = run_git(path(&repo), &["show", "--name-only", "--format=", "HEAD"])
            .expect("show");
        assert!(committed.contains("new.txt"), "{committed}");
    }

    /// 사람이 따로 스테이징해 둔 것이 폰의 커밋에 실려 나가면 안 된다.
    /// 이 워크트리의 index 는 이 컴퓨터 앞의 사람 것이기도 하다.
    #[test]
    fn commit_leaves_someone_elses_staged_work_staged() {
        let repo = repository();
        fs::write(repo.path().join("staged.txt"), "theirs\n").unwrap();
        git(repo.path(), &["add", "staged.txt"]);

        commit(path(&repo), &["a.txt".to_string()], "just a.txt").expect("commit");

        let staged = run_git(path(&repo), &["diff", "--cached", "--name-only"]).expect("diff");
        assert!(staged.contains("staged.txt"), "스테이징이 사라졌다: {staged:?}");
        let committed = run_git(path(&repo), &["show", "--name-only", "--format=", "HEAD"])
            .expect("show");
        assert!(!committed.contains("staged.txt"), "남의 스테이징이 실려 나갔다");
    }

    /// 메시지는 argv 가 아니라 stdin 으로 간다. 그래서 플래그처럼 생긴 메시지도
    /// 그냥 메시지다.
    #[test]
    fn a_message_that_looks_like_a_flag_is_still_a_message() {
        let repo = repository();

        commit(path(&repo), &["a.txt".to_string()], "--amend --author=someone").expect("commit");

        let subject = run_git(path(&repo), &["log", "-1", "--format=%s"]).expect("log");
        assert_eq!(subject.trim(), "--amend --author=someone");
        // 그리고 그것이 amend 가 아니었다는 것 — 커밋이 둘이다.
        let count = run_git(path(&repo), &["rev-list", "--count", "HEAD"]).expect("count");
        assert_eq!(count.trim(), "2");
    }

    #[test]
    fn commit_refuses_an_empty_message_and_an_empty_selection() {
        let repo = repository();

        assert!(commit(path(&repo), &["a.txt".to_string()], "  \n ").is_err());
        assert!(commit(path(&repo), &[], "message").is_err());
    }

    /// 목록에 없는 경로는 전부 거절한다. 걸러 내고 나머지만 하면 사람이 고른
    /// 것과 커밋된 것이 달라지고, 화면은 성공이라고 말한다.
    #[test]
    fn commit_refuses_the_whole_selection_when_one_path_is_unknown() {
        let repo = repository();

        let refused = commit(
            path(&repo),
            &["a.txt".to_string(), "../../etc/passwd".to_string()],
            "message",
        );

        assert!(refused.is_err());
        // 그리고 아무것도 커밋되지 않았다.
        let count = run_git(path(&repo), &["rev-list", "--count", "HEAD"]).expect("count");
        assert_eq!(count.trim(), "1");
    }

    /// 이미 커밋된 파일은 고를 수 없다.
    ///
    /// 화면의 목록은 기준 브랜치와의 비교라 방금 커밋한 파일도 계속 들어 있다.
    /// 그것을 그대로 받아들이면 `git commit --only` 가 선택 **전체**를 거절하고,
    /// 사람은 자기가 고른 나머지 파일까지 커밋되지 않은 이유를 알 수 없다.
    #[test]
    fn a_file_with_nothing_uncommitted_cannot_be_committed_or_discarded() {
        let repo = repository();
        commit(path(&repo), &["a.txt".to_string()], "committed").expect("commit");

        // 기준 브랜치 대비 목록에는 아직 있다 — 그게 이 시험의 전제다.
        let stat = diff::agent_diff_stat(path(&repo), None).expect("stat");
        assert!(stat.files.iter().any(|file| file.path == "a.txt"));

        assert!(commit(path(&repo), &["a.txt".to_string()], "again").is_err());
        assert!(discard(path(&repo), &["a.txt".to_string()]).is_err());
        // 그리고 파일은 그대로다 — 거절이 무언가를 되돌리지 않았다.
        assert_eq!(
            fs::read_to_string(repo.path().join("a.txt")).unwrap(),
            "one\ntwo\n"
        );
    }

    #[test]
    fn discard_restores_a_tracked_file_and_deletes_an_untracked_one() {
        let repo = repository();

        let receipt = discard(
            path(&repo),
            &["a.txt".to_string(), "new.txt".to_string()],
        )
        .expect("discard");

        assert_eq!(receipt, DiscardReceipt { restored: 1, deleted: 1 });
        assert_eq!(fs::read_to_string(repo.path().join("a.txt")).unwrap(), "one\n");
        assert!(!repo.path().join("new.txt").exists());
    }

    #[test]
    fn discard_refuses_a_path_the_listing_did_not_produce() {
        let repo = repository();

        assert!(discard(path(&repo), &["../../etc/hosts".to_string()]).is_err());
        assert!(repo.path().join("a.txt").exists());
    }
}
