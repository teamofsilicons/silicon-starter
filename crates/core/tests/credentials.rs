//! A starter that is shared must not contain real credentials, in any version of any file.
use silicon_starter_core::{SEED_YAML, local};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

// Made up. No silicon has these.
const TOKEN: &str = "stk-7b2e90c4d1f6";
const ANSWER: &str = "correct horse battery";

struct Project(PathBuf);

impl Project {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("starter-check-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        let project = Self(path);
        project.git(&["init", "-q", "-b", "main"]);
        project.write("silicon.yaml", SEED_YAML);
        project.commit("Initialize starter");
        project
    }

    /// The same with a recipe and its saved answers, which Git ignores.
    fn seeded(answers: serde_json::Value) -> Self {
        let project = Self::new();
        project.write(
            ".starterbase/starter.yaml",
            "schema: 1\nvariables:\n  purpose: {type: string, default: Help}\n  password: {type: secret, default: \"\"}\nfiles: []\n",
        );
        project.write(".starterbase/.gitignore", "/.state/\n");
        project.commit("Add a recipe");
        project.write(
            ".starterbase/.state/state.json",
            serde_json::json!({"source_id":"s.a","revision":"local","answers":answers,"generated":["silicon.yaml"]}).to_string(),
        );
        project
    }

    fn git(&self, args: &[&str]) -> String {
        let output = Command::new("git")
            .args(["-c", "user.name=Test", "-c", "user.email=test@localhost"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    fn write(&self, name: &str, text: impl AsRef<[u8]>) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn commit(&self, message: &str) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--allow-empty", "-m", message]);
        self.git(&["rev-parse", "--short", "HEAD"])
    }

    fn token(&self, token: &str) {
        self.write(
            "silicon.yaml",
            SEED_YAML.replace("local-development-token", token),
        );
    }

    fn passes(&self) {
        local::ensure_publishable_history(&self.0).unwrap();
    }

    fn refused(&self) -> String {
        let problem = local::ensure_publishable_history(&self.0).unwrap_err();
        assert!(!problem.contains("7b2e90c4d1f6"), "{problem}");
        assert!(!problem.contains(ANSWER), "{problem}");
        assert_eq!(local::bundle(&self.0).unwrap_err(), problem);
        problem
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn has(text: &str, parts: &[&str]) {
    for part in parts {
        assert!(text.contains(part), "{part:?} is not in:\n{text}");
    }
}

#[test]
fn a_token_in_the_newest_commit() {
    let project = Project::new();
    project.passes();
    let clean = project.git(&["rev-parse", "--short", "HEAD"]);
    project.token(TOKEN);
    project.commit("Configure");
    let problem = project.refused();
    has(
        &problem,
        &[
            "another secret in `silicon.yaml`.\n",
            &format!("git reset --soft {clean}\n"),
            "take it out of `silicon.yaml` by hand",
            "starter commit",
            "get a new one",
        ],
    );
    assert!(!problem.contains("in commit"), "{problem}");
    // What the message says works.
    project.git(&["reset", "-q", "--soft", &clean]);
    project.token("\"\"");
    project.commit("Configure");
    project.passes();
}

#[test]
fn a_token_in_an_older_commit() {
    let project = Project::new();
    let clean = project.git(&["rev-parse", "--short", "HEAD"]);
    project.token(TOKEN);
    let old = project.commit("Configure");
    project.token("\"\"");
    project.commit("Take it out");
    project.write("notes.md", "More work\n");
    project.commit("More work");
    let problem = project.refused();
    has(
        &problem,
        &[
            &format!("`silicon.yaml` in commit {old}"),
            "Your newest files are fine",
            &format!("git reset --soft {clean}\n"),
        ],
    );
    assert!(!problem.contains("by hand"), "{problem}");
    project.git(&["reset", "-q", "--soft", &clean]);
    project.commit("All of it");
    project.passes();
    assert!(project.0.join("notes.md").is_file());
}

#[test]
fn a_token_in_the_first_commit() {
    let project = Project::new();
    project.git(&["update-ref", "-d", "HEAD"]);
    project.token(TOKEN);
    project.commit("Initialize starter");
    project.token("\"\"");
    project.commit("Take it out");
    has(&project.refused(), &["  git update-ref -d HEAD\n"]);
    project.git(&["update-ref", "-d", "HEAD"]);
    project.commit("A new start");
    project.passes();
}

#[test]
fn a_saved_secret_answer_in_any_file() {
    let project = Project::seeded(serde_json::json!({
        "password": ANSWER, "purpose": "Research for the whole team", "gone": "an answer to an old question",
    }));
    project.write("README.md", "Research for the whole team\n");
    project.commit("Explain it");
    project.passes();
    project.write("tools/config.json", format!("{{\"p\":\"{ANSWER}\"}}"));
    project.commit("Add a tool");
    has(
        &project.refused(),
        &["take it out of `tools/config.json` by hand"],
    );
    project.write("notes.md", ANSWER);
    project.commit("Add a note");
    has(
        &project.refused(),
        &[
            "another secret in `notes.md` and `tools/config.json`.\n",
            "take it out of `notes.md` and `tools/config.json` by hand",
        ],
    );
    project.git(&["reset", "-q", "--hard", "HEAD~1"]);
    fs::remove_file(project.0.join("tools/config.json")).unwrap();
    project.commit("Remove the tool");
    has(&project.refused(), &["`tools/config.json` in commit"]);

    // A file that `starter seed` writes has a shorter way out.
    let project = Project::seeded(serde_json::json!({"password": ANSWER}));
    project.write("silicon.yaml", format!("{SEED_YAML}# {ANSWER}\n"));
    project.commit("Seed");
    has(
        &project.refused(),
        &["  starter seed --defaults --set password=\n"],
    );

    // No recipe says what this answer is.
    let project = Project::seeded(serde_json::json!({"gone": "an answer to an old question"}));
    project.write("a.txt", "an answer to an old question");
    project.commit("Add a file");
    project.refused();
}

#[test]
fn the_type_of_an_answer_can_be_older_than_the_recipe() {
    let project = Project::seeded(serde_json::json!({"password": ANSWER, "purpose": "x"}));
    project.write("a.txt", ANSWER);
    project.write(
        ".starterbase/starter.yaml",
        "schema: 1\nvariables:\n  purpose: {type: string, default: Help}\n",
    );
    project.commit("Drop the question");
    project.refused();
}

#[test]
fn a_token_as_a_cel_literal() {
    for token in ["\"{\\\"7b2e90c4d1f6\\\"}\"", "'{\"stk-7b2e90c4d1f6\"}'"] {
        let project = Project::new();
        project.token(token);
        project.commit("Seed");
        has(&project.refused(), &["`silicon.yaml`"]);
    }
    let project = Project::new();
    project.token("\"{\\\"\\\"}\"");
    project.commit("Seed");
    project.passes();
}

#[test]
fn every_side_of_a_merge() {
    // Only on the other side, and taken out again before the merge.
    let project = Project::new();
    project.git(&["checkout", "-q", "-b", "side"]);
    project.write("side.txt", TOKEN);
    project.commit("Try something");
    fs::remove_file(project.0.join("side.txt")).unwrap();
    project.commit("Undo it");
    project.git(&["checkout", "-q", "main"]);
    project.write("main.txt", "main");
    let main = project.commit("Go on");
    project.passes();
    project.git(&["merge", "-q", "--no-ff", "-m", "Merge", "side"]);
    has(
        &project.refused(),
        &["`side.txt` in commit", &format!("git reset --soft {main}")],
    );

    // Only in the merge commit itself.
    let project = Project::new();
    project.git(&["checkout", "-q", "-b", "side"]);
    project.write("side.txt", "side");
    project.commit("Side");
    project.git(&["checkout", "-q", "main"]);
    project.write("main.txt", "main");
    project.commit("Main");
    project.git(&["merge", "-q", "--no-commit", "--no-ff", "side"]);
    project.write("extra.txt", TOKEN);
    project.commit("Merge");
    fs::remove_file(project.0.join("extra.txt")).unwrap();
    project.commit("Undo it");
    has(&project.refused(), &["`extra.txt` in commit"]);
}

#[test]
fn saved_answers_on_any_side_of_a_merge() {
    let project = Project::new();
    project.git(&["checkout", "-q", "-b", "side"]);
    project.write(".starterbase/.state/state.json", "{}");
    project.commit("Add");
    fs::remove_dir_all(project.0.join(".starterbase")).unwrap();
    project.commit("Remove");
    project.git(&["checkout", "-q", "main"]);
    project.write("main.txt", "main");
    project.commit("Main");
    project.git(&["merge", "-q", "--no-ff", "-m", "Merge", "side"]);
    has(&project.refused(), &[".starterbase/.state contains"]);
}

#[test]
fn commit_messages_and_file_names() {
    let project = Project::new();
    let commit = project.commit(&format!("Use {TOKEN}"));
    has(
        &project.refused(),
        &[&format!("the message of commit {commit}")],
    );

    let project = Project::new();
    project.write(&format!("{TOKEN}.txt"), "hello");
    project.commit("Add a file");
    has(&project.refused(), &["the name of a file"]);
}

#[test]
fn unusual_files() {
    let project = Project::new();
    let mut large = vec![0u8; 3_000_000];
    for (index, byte) in large.iter_mut().enumerate() {
        *byte = (index * 31 % 251) as u8;
    }
    project.write("large.bin", &large);
    project.write("empty", "");
    project.write("new\nline \"quote\" ü.txt", "text");
    #[cfg(unix)]
    std::os::unix::fs::symlink("silicon.yaml", project.0.join("link")).unwrap();
    let head = project.git(&["rev-parse", "HEAD"]);
    project.git(&[
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("160000,{head},module"),
    ]);
    project.git(&["add", "large.bin", "empty", "."]);
    project.git(&["commit", "-q", "-m", "Unusual files"]);
    project.passes();

    large.extend_from_slice(format!("\0\0{TOKEN}\0").as_bytes());
    project.write("large.bin", &large);
    project.git(&["add", "large.bin"]);
    project.git(&["commit", "-q", "-m", "A binary file"]);
    has(&project.refused(), &["`large.bin`"]);
    project.git(&["reset", "-q", "--hard", "HEAD~1"]);
    project.write("new\nline \"quote\" ü.txt", TOKEN);
    project.git(&["add", "-A", "--", "new*"]);
    project.git(&["commit", "-q", "-m", "An odd name"]);
    has(&project.refused(), &["`new?line \"quote\" ü.txt`"]);
}

#[test]
fn old_versions_that_yaml_cannot_read() {
    let project = Project::new();
    project.write("silicon.yaml", "silicon:\n  id: [\n  token: \"\"\n");
    project.commit("Broken");
    project.write("silicon.yaml", SEED_YAML);
    project.commit("Repaired");
    project.passes();
    project.write("silicon.yaml", "silicon:\n  id: [\n  token: 7b2e90c4d1f6\n");
    project.commit("Broken again");
    project.write("silicon.yaml", SEED_YAML);
    project.commit("Repaired again");
    has(&project.refused(), &["`silicon.yaml` in commit"]);
}

#[test]
fn sources_and_defaults_of_a_recipe() {
    let project = Project::seeded(serde_json::json!({}));
    project.write(
        ".starterbase/starter.yaml",
        "schema: 1\nvariables: {}\nfiles:\n  - {from: base.txt.tmpl, to: silicon.yaml}\n",
    );
    project.write(
        ".starterbase/base.txt.tmpl",
        "silicon:\n  token: {{ var.t | tojson }}\n",
    );
    project.commit("A recipe");
    project.passes();
    project.write(
        ".starterbase/base.txt.tmpl",
        "silicon:\n  token: \"7b2e90c4d1f6\"\n",
    );
    project.commit("A literal");
    has(&project.refused(), &["`.starterbase/base.txt.tmpl`"]);

    let project = Project::seeded(serde_json::json!({}));
    project.write(
        ".starterbase/starter.yaml",
        format!("schema: 1\nvariables:\n  p: {{type: secret, default: {ANSWER}}}\n"),
    );
    project.commit("A default");
    has(&project.refused(), &["`.starterbase/starter.yaml`"]);
}

#[test]
fn the_current_silicon_yaml_that_git_does_not_have() {
    let project = Project::new();
    project.git(&["rm", "-q", "--cached", "silicon.yaml"]);
    project.write(".gitignore", "silicon.yaml\n");
    project.commit("Ignore it");
    project.passes();
    project.token(TOKEN);
    let problem = project.refused();
    has(&problem, &["another secret in `silicon.yaml`.\n"]);
    assert!(!problem.contains("git reset"), "{problem}");
}

#[test]
fn a_release_of_any_commit() {
    let project = Project::new();
    let id = |name: &str| project.git(&["rev-parse", name]);
    let first = id("HEAD");
    project.token(TOKEN);
    project.commit("Configure");
    let bad = id("HEAD");
    local::ensure_publishable_commit(&project.0, &first).unwrap();
    let problem = local::ensure_publishable_commit(&project.0, &bad).unwrap_err();
    has(&problem, &["git reset --soft"]);

    // The better `main` is there already.
    project.git(&["reset", "-q", "--hard", &first]);
    let problem = local::ensure_publishable_commit(&project.0, &bad).unwrap_err();
    has(&problem, &["`silicon.yaml` in commit", "publish `latest`"]);
    assert!(!problem.contains("7b2e90c4d1f6"), "{problem}");

    let missing = "1".repeat(40);
    for commit in ["", &missing] {
        assert!(local::ensure_publishable_commit(&project.0, commit).is_err());
    }
}

#[test]
fn a_history_that_git_cannot_read_or_shows_differently() {
    let project = Project::new();
    project.write("a.txt", TOKEN);
    project.commit("Add");
    let bad = project.git(&["rev-parse", "HEAD:a.txt"]);
    project.write("a.txt", "fine");
    project.commit("Change");
    let good = project.git(&["rev-parse", "HEAD:a.txt"]);
    project.git(&["replace", &bad, &good]);
    project.refused();

    let project = Project::new();
    let id = project.git(&["rev-parse", "HEAD:silicon.yaml"]);
    fs::remove_file(project.0.join(object(&id))).unwrap();
    let problem = local::ensure_publishable_history(&project.0).unwrap_err();
    has(&problem, &["cannot read"]);
}

fn object(id: &str) -> PathBuf {
    Path::new(".git/objects").join(&id[..2]).join(&id[2..])
}
