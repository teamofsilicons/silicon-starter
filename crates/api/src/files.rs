//! Read Git objects without a working tree, filters, or symlink traversal.
use serde::Serialize;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::{Semaphore, SemaphorePermit, oneshot},
    task::JoinError,
};
use uuid::Uuid;

const MAX_BUNDLE_BYTES: usize = 32 * 1024 * 1024;
const MAX_TREE_BYTES: usize = 1024 * 1024;
const MAX_FILES: usize = 500;
const MAX_FILE_BYTES: usize = 128 * 1024;
const MAX_CONTENT_BYTES: usize = 1024 * 1024;
const TIME_LIMIT: Duration = Duration::from_secs(20);
/// Git works for this many requests side by side; the others wait.
static TURNS: Semaphore = Semaphore::const_new(2);

/// Ask for it before loading the bundle, so that waiting requests need no memory for theirs.
pub async fn turn() -> SemaphorePermit<'static> {
    TURNS.acquire().await.expect("it is never closed")
}

#[derive(Serialize)]
pub struct RepositoryFiles {
    pub commit: Option<String>,
    pub draft: bool,
    pub truncated: bool,
    pub files: Vec<RepositoryFile>,
    pub template: Option<serde_json::Value>,
    pub template_error: Option<String>,
}

#[derive(Serialize)]
pub struct RepositoryFile {
    pub path: String,
    pub size: u64,
    pub kind: &'static str,
    pub content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
}

pub fn draft(yaml: String) -> RepositoryFiles {
    let size = yaml.len() as u64;
    let large = yaml.len() > MAX_FILE_BYTES;
    RepositoryFiles {
        commit: None,
        draft: true,
        truncated: false,
        files: vec![RepositoryFile {
            path: "silicon.yaml".into(),
            size,
            kind: "file",
            content: (!large).then_some(yaml),
            reason: large.then_some("large"),
        }],
        template: None,
        template_error: None,
    }
}

// Parse author-supplied metadata only. Viewing a starter must never resolve answers or run scripts.
fn template_preview(files: &[RepositoryFile]) -> (Option<serde_json::Value>, Option<String>) {
    let Some(file) = files
        .iter()
        .find(|file| file.path == ".starterbase/starter.yaml")
    else {
        return (None, None);
    };
    let Some(content) = &file.content else {
        return (
            None,
            Some(format!(
                "starter.yaml cannot be read as text ({})",
                file.reason.unwrap_or("unavailable")
            )),
        );
    };
    let result = silicon_starter_core::template::parse_recipe(content).and_then(|recipe| {
        let mut preview = serde_json::to_value(&recipe).map_err(|error| error.to_string())?;
        let variables = recipe
            .variables
            .iter()
            .map(|(name, variable)| {
                let mut value =
                    serde_json::to_value(variable).map_err(|error| error.to_string())?;
                value["name"] = serde_json::Value::String(name.clone());
                Ok(value)
            })
            .collect::<Result<Vec<_>, String>>()?;
        preview["variables"] = serde_json::Value::Array(variables);
        Ok(preview)
    });
    match result {
        Ok(preview) => (Some(preview), None),
        Err(error) => (None, Some(error)),
    }
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(place: &Path) -> Result<Self, &'static str> {
        let path = place.join(format!("starter-files-{}", Uuid::now_v7()));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(&path)
            .map_err(|_| "cannot create repository workspace")?;
        Ok(Self(path))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const INVALID: &str = "repository bundle or commit is invalid";

/// Starts git in `running`, where the caller ends it if the work is left early.
/// The settings and the limit keep git small, also with very large files; macOS ignores the limit.
fn start<'a>(
    running: &'a mut Option<Child>,
    repo: &Path,
    args: &[&str],
    input: Stdio,
) -> Result<&'a mut Child, &'static str> {
    let child = Command::new("sh")
        .args([
            "-c",
            r#"ulimit -v 262144 2>/dev/null; exec git "$@""#,
            "git",
        ])
        .args(["-c", "core.hooksPath=/dev/null", "-c", "init.templateDir="])
        .args(["-c", "core.bigFileThreshold=1m", "-c", "pack.threads=1"])
        .args(["-c", "core.deltaBaseCacheLimit=16m"])
        .args(args)
        .current_dir(repo)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .stdin(input)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "git is unavailable")?;
    Ok(running.insert(child))
}
/// Runs git to its end.
async fn git(
    running: &mut Option<Child>,
    repo: &Path,
    args: &[&str],
    input: Stdio,
    limit: usize,
) -> Result<Vec<u8>, &'static str> {
    let child = start(running, repo, args, input)?;
    let mut output = Vec::new();
    let read = child
        .stdout
        .take()
        .expect("it is piped")
        .take(limit as u64 + 1)
        .read_to_end(&mut output)
        .await;
    if read.is_err() || output.len() > limit {
        return Err("repository exceeds the browsing limit");
    }
    let ended = child
        .wait()
        .await
        .map_err(|_| "cannot read git process status")?;
    *running = None;
    if ended.code() == Some(127) {
        return Err("git is unavailable");
    }
    if !ended.success() {
        return Err(INVALID);
    }
    Ok(output)
}

/// One git process that hands out the contents of a repository, one after the other.
struct Contents {
    ask: ChildStdin,
    answers: BufReader<ChildStdout>,
}
impl Contents {
    fn of(running: &mut Option<Child>, repo: &Path) -> Result<Self, &'static str> {
        let child = start(running, repo, &["cat-file", "--batch"], Stdio::piped())?;
        Ok(Self {
            ask: child.stdin.take().expect("it is piped"),
            answers: BufReader::new(child.stdout.take().expect("it is piped")),
        })
    }
    async fn blob(&mut self, id: &str, size: usize) -> Result<Vec<u8>, &'static str> {
        let question = format!("{id}\n");
        self.ask
            .write_all(question.as_bytes())
            .await
            .map_err(|_| INVALID)?;
        let mut head = Vec::new();
        (&mut self.answers)
            .take(200)
            .read_until(b'\n', &mut head)
            .await
            .map_err(|_| INVALID)?;
        if !head.starts_with(format!("{id} blob ").as_bytes()) {
            return Err(INVALID);
        }
        if head != format!("{id} blob {size}\n").as_bytes() {
            return Err("git blob size does not match the tree");
        }
        // A line break follows the content.
        let mut bytes = vec![0; size + 1];
        self.answers
            .read_exact(&mut bytes)
            .await
            .map_err(|_| INVALID)?;
        bytes.pop();
        Ok(bytes)
    }
}

/// Where the pack begins in a bundle that needs nothing else. Git's own `bundle unbundle` starts a
/// second process for the pack, which would go on when the first one is ended.
fn pack_start(bundle: &[u8]) -> Option<usize> {
    let end = bundle.windows(2).position(|pair| pair == b"\n\n")?;
    let mut lines = bundle[..end].split(|byte| *byte == b'\n');
    if !matches!(lines.next()?, b"# v2 git bundle" | b"# v3 git bundle") {
        return None;
    }
    lines
        .all(|line| {
            let id = line.split(|byte| *byte == b' ').next().unwrap_or_default();
            line.starts_with(b"@object-format=")
                || matches!(id.len(), 40 | 64) && id.iter().all(u8::is_ascii_hexdigit)
        })
        .then_some(end + 2)
}

/// The files of a commit. When the request that waits for them is cut off, the work ends too.
pub async fn read_bundle(
    turn: SemaphorePermit<'static>,
    bundle: Vec<u8>,
    commit: String,
) -> Result<Result<RepositoryFiles, &'static str>, JoinError> {
    read_in(std::env::temp_dir(), TIME_LIMIT, turn, bundle, commit).await
}
async fn read_in(
    place: PathBuf,
    time_limit: Duration,
    turn: SemaphorePermit<'static>,
    bundle: Vec<u8>,
    commit: String,
) -> Result<Result<RepositoryFiles, &'static str>, JoinError> {
    let (_waiting, cut_off) = oneshot::channel::<()>();
    // A task of its own, because cleaning up has to wait for the process even after a cut-off.
    tokio::spawn(async move {
        let _turn = turn;
        let temp = TempDir::new(&place)?;
        let mut running = None;
        let result = tokio::select! {
            result = read(&mut running, &temp.0, bundle, commit) => result,
            () = tokio::time::sleep(time_limit) => Err("reading the repository took too long"),
            _ = cut_off => Err("nobody waits for this repository"),
        };
        // First the process, then its folder: a running one could still write into it.
        if let Some(mut process) = running {
            let _ = process.kill().await;
        }
        drop(temp);
        result
    })
    .await
}
async fn read(
    running: &mut Option<Child>,
    temp: &Path,
    bundle: Vec<u8>,
    commit: String,
) -> Result<RepositoryFiles, &'static str> {
    if bundle.len() > MAX_BUNDLE_BYTES {
        return Err("repository bundle exceeds the browsing limit");
    }
    if !matches!(commit.len(), 40 | 64) || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("repository has no valid full commit id");
    }
    let start = pack_start(&bundle).ok_or(INVALID)?;
    let repo = temp.join("repo.git");
    let pack_path = temp.join("repository.pack");
    tokio::fs::write(&pack_path, &bundle[start..])
        .await
        .map_err(|_| "cannot stage repository bundle")?;
    drop(bundle);
    let format = if commit.len() == 64 {
        "--object-format=sha256"
    } else {
        "--object-format=sha1"
    };
    let init = ["init", "--bare", "--quiet", format, "repo.git"];
    git(running, temp, &init, Stdio::null(), MAX_TREE_BYTES).await?;
    let pack = fs::File::open(&pack_path).map_err(|_| "cannot stage repository bundle")?;
    let index = ["index-pack", "--stdin", "--fix-thin"];
    git(running, &repo, &index, pack.into(), MAX_TREE_BYTES).await?;
    let kind = ["cat-file", "-t", &commit];
    if git(running, &repo, &kind, Stdio::null(), 16).await? != b"commit\n" {
        return Err("repository reference is not a commit");
    }
    let list = ["ls-tree", "-rlz", &commit];
    let tree = git(running, &repo, &list, Stdio::null(), MAX_TREE_BYTES).await?;
    let mut contents = Contents::of(running, &repo)?;
    let mut files = Vec::new();
    let mut content_bytes = 0;
    let mut truncated = false;
    // ponytail: preview at most 500 files / 1 MiB; add paged blob endpoints for larger repositories.
    for entry in tree.split(|b| *b == 0).filter(|entry| !entry.is_empty()) {
        if files.len() == MAX_FILES {
            truncated = true;
            break;
        }
        let tab = entry
            .iter()
            .position(|b| *b == b'\t')
            .ok_or("invalid git tree entry")?;
        let fields: Vec<_> = std::str::from_utf8(&entry[..tab])
            .map_err(|_| "invalid git tree entry")?
            .split_whitespace()
            .collect();
        if fields.len() != 4 {
            return Err("invalid git tree entry");
        }
        let path = std::str::from_utf8(&entry[tab + 1..])
            .map_err(|_| "repository filenames must be UTF-8")?
            .to_owned();
        let submodule = fields[1] == "commit";
        let size = if submodule {
            0
        } else {
            fields[3]
                .parse::<u64>()
                .map_err(|_| "invalid git blob size")?
        };
        let (kind, mut reason) = match fields[0] {
            "120000" => ("symlink", Some("symlink")),
            "160000" => ("submodule", Some("submodule")),
            "100644" | "100755" => ("file", None),
            _ => return Err("unsupported git tree entry"),
        };
        let mut content = None;
        if reason.is_none() {
            if size > MAX_FILE_BYTES as u64 {
                reason = Some("large");
            } else if content_bytes + size as usize > MAX_CONTENT_BYTES {
                reason = Some("response_limit");
            } else {
                let bytes = contents.blob(fields[2], size as usize).await?;
                if bytes.contains(&0) {
                    reason = Some("binary");
                } else if let Ok(text) = String::from_utf8(bytes) {
                    content_bytes += text.len();
                    content = Some(text);
                } else {
                    reason = Some("binary");
                }
            }
        }
        files.push(RepositoryFile {
            path,
            size,
            kind,
            content,
            reason,
        });
    }
    let (template, template_error) = template_preview(&files);
    Ok(RepositoryFiles {
        commit: Some(commit),
        draft: false,
        truncated,
        files,
        template,
        template_error,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder for one test.
    fn place() -> TempDir {
        TempDir::new(&std::env::temp_dir()).unwrap()
    }
    async fn run(repo: &Path, args: &[&str]) -> String {
        let made = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["-c", "core.bigFileThreshold=1m"])
            .args(args)
            .current_dir(repo)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .await
            .unwrap();
        assert!(made.status.success(), "{args:?}: {made:?}");
        String::from_utf8(made.stdout).unwrap().trim().into()
    }
    /// What a push sends: the bundle and the commit.
    async fn bundle_of(files: &[(&str, &[u8])], zeros: u64, format: &str) -> (Vec<u8>, String) {
        let repo = place();
        run(&repo.0, &["init", "--quiet", format]).await;
        for (name, content) in files {
            fs::write(repo.0.join(name), content).unwrap();
        }
        if zeros > 0 {
            let file = fs::File::create(repo.0.join("zeros.bin")).unwrap();
            file.set_len(zeros).unwrap();
        }
        run(&repo.0, &["add", "--all"]).await;
        run(&repo.0, &["commit", "--quiet", "--message", "all"]).await;
        run(&repo.0, &["bundle", "create", ".git/out.bundle", "HEAD"]).await;
        let commit = run(&repo.0, &["rev-parse", "HEAD"]).await;
        (fs::read(repo.0.join(".git/out.bundle")).unwrap(), commit)
    }

    #[tokio::test]
    async fn files_come_back_from_both_kinds_of_repositories() {
        for format in ["--object-format=sha1", "--object-format=sha256"] {
            let files: [(&str, &[u8]); 3] = [
                ("a.md", "Grüße 🌱".as_bytes()),
                ("b.bin", b"\0\x01"),
                ("empty", b""),
            ];
            let (bundle, commit) = bundle_of(&files, 0, format).await;
            let read = read_bundle(turn().await, bundle.clone(), commit.clone())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(read.commit.as_deref(), Some(commit.as_str()));
            let seen: Vec<_> = read
                .files
                .iter()
                .map(|f| (f.path.as_str(), f.size, f.content.as_deref(), f.reason))
                .collect();
            assert_eq!(
                seen,
                [
                    ("a.md", 12, Some("Grüße 🌱"), None),
                    ("b.bin", 2, None, Some("binary")),
                    ("empty", 0, Some(""), None),
                ]
            );
            for (broken, commit) in [
                (bundle[..bundle.len() - 9].to_vec(), commit.clone()),
                (b"no bundle".to_vec(), commit.clone()),
                (bundle, "0".repeat(commit.len())),
            ] {
                let read = read_bundle(turn().await, broken, commit).await.unwrap();
                assert_eq!(
                    read.err().unwrap(),
                    "repository bundle or commit is invalid"
                );
            }
        }
    }

    #[tokio::test]
    async fn a_very_large_file_is_listed_and_not_loaded() {
        let size = 300 * 1024 * 1024;
        let small: [(&str, &[u8]); 1] = [("a.md", b"small")];
        let (bundle, commit) = bundle_of(&small, size, "--object-format=sha1").await;
        assert!(bundle.len() < 1024 * 1024);
        let read = read_bundle(turn().await, bundle, commit).await.unwrap();
        let files = read.unwrap().files;
        assert_eq!(files[0].content.as_deref(), Some("small"));
        assert_eq!(
            (files[1].size, files[1].reason, files[1].content.is_none()),
            (size, Some("large"), true)
        );
    }

    #[tokio::test]
    async fn many_files_come_from_one_process_in_their_order() {
        let names: Vec<_> = (0..510).map(|n| format!("f{n:03}.txt")).collect();
        let texts: Vec<_> = names.iter().map(|name| format!("{name}\n\n")).collect();
        let files: Vec<_> = names
            .iter()
            .zip(&texts)
            .map(|(name, text)| (name.as_str(), text.as_bytes()))
            .collect();
        let (bundle, commit) = bundle_of(&files, 0, "--object-format=sha1").await;
        let read = read_bundle(turn().await, bundle, commit).await.unwrap();
        let read = read.unwrap();
        assert!(read.truncated);
        assert_eq!(read.files.len(), MAX_FILES);
        for (file, text) in read.files.iter().zip(&texts) {
            assert_eq!(file.content.as_ref(), Some(text));
        }
    }

    #[tokio::test]
    async fn an_unchanged_repository_is_not_read_again() {
        use crate::{
            Visibility,
            testing::{ALICE, BOB, body, headers, state},
        };
        use axum::extract::{Path, State};
        let s = state().await;
        let small: [(&str, &[u8]); 1] = [("a.md", b"small")];
        let (bundle, commit) = bundle_of(&small, 0, "--object-format=sha1").await;
        crate::tests::pushed(&s, "s.udd", Visibility::Private, &bundle).await;
        let change = async |statement: &'static str, value: &str| {
            let done = sqlx::query(statement).bind(value).execute(&s.db).await;
            assert_eq!(done.unwrap().rows_affected(), 1);
        };
        change("UPDATE starter_bundles SET commit_id = $1", &commit).await;
        let ask = async |account: &str, known: Option<&str>| {
            let mut headers = headers(account);
            if let Some(known) = known {
                headers.insert("if-none-match", known.parse().unwrap());
            }
            crate::files(State(s.clone()), headers, Path("s.udd".into())).await
        };
        let full = ask(ALICE, None).await.unwrap();
        let tag = full.headers()["etag"].to_str().unwrap().to_owned();
        assert_eq!(body(full).await["files"][0]["content"], "small");
        let same = ask(ALICE, Some(&tag)).await.unwrap();
        assert_eq!(same.status(), 304);
        assert_eq!(same.headers()["cache-control"], "private, no-cache");
        assert_eq!(ask(BOB, Some(&tag)).await.unwrap_err().0, 404);
        // Another file is another answer, and this one is not in the bucket.
        let other = "0".repeat(64);
        change("UPDATE starter_bundles SET sha256 = $1", &other).await;
        assert_eq!(ask(ALICE, Some(&tag)).await.unwrap_err().0, 503);
    }

    fn left_in(place: &TempDir) -> usize {
        fs::read_dir(&place.0).unwrap().count()
    }
    #[tokio::test]
    async fn nothing_is_left_after_an_error_the_time_limit_or_a_cut_off() {
        let small: [(&str, &[u8]); 1] = [("a.md", b"small")];
        let (bundle, commit) = bundle_of(&small, 100 * 1024 * 1024, "--object-format=sha1").await;
        let place = place();
        let read = async |limit, bundle, commit| {
            let turn = turn().await;
            read_in(place.0.clone(), limit, turn, bundle, commit).await
        };
        let failed = read(TIME_LIMIT, bundle.clone(), "0".repeat(40)).await;
        assert!(failed.unwrap().is_err());
        assert_eq!(left_in(&place), 0);
        let late = read(Duration::from_millis(30), bundle.clone(), commit.clone()).await;
        assert_eq!(
            late.unwrap().err().unwrap(),
            "reading the repository took too long"
        );
        assert_eq!(left_in(&place), 0);
        let cut_off = read(TIME_LIMIT, bundle, commit);
        let cut_off = tokio::time::timeout(Duration::from_millis(30), cut_off).await;
        assert!(cut_off.is_err());
        // The folder goes after the process has ended.
        for _ in 0..200 {
            if left_in(&place) == 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the folder is still there");
    }
}
