//! `starter push` and `starter publish` check a starter before they send or change anything.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use silicon_starter_core::local;
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

// Made up. No silicon has it.
const TOKEN: &str = "stk-7b2e90c4d1f6";

/// A project with a recipe, a made-up sign-in, and an API that only counts requests.
struct Place {
    folder: PathBuf,
    api: String,
    requests: Arc<AtomicUsize>,
}

impl Place {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let api = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(AtomicUsize::new(0));
        let count = requests.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                count.fetch_add(1, Ordering::SeqCst);
                // The answer closes the connection, so the request does not have to be read as HTTP.
                let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
                let mut buffer = [0; 65536];
                while matches!(stream.read(&mut buffer), Ok(1..)) {}
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}",
                );
            }
        });
        let folder = std::env::temp_dir().join(format!("starter-send-{}", uuid::Uuid::new_v4()));
        let place = Self {
            folder,
            api,
            requests,
        };
        let context = json!({"profile": "default", "context_id": uuid::Uuid::new_v4(), "actor_id": uuid::Uuid::new_v4()});
        place.private(
            &place
                .folder
                .join("home/.starter/profiles/default")
                .join(format!(
                    "{:x}/session.json",
                    Sha256::digest(place.api.as_bytes())
                )),
            &json!({
                "api": place.api, "profile": "default", "session_id": "made-up",
                "context_id": context["context_id"],
                "actor": {"uuid": context["actor_id"], "kind": "carbon", "id": "c:test"},
                "expires_at": chrono::Utc::now().timestamp() + 3600,
            }),
        );

        place.write(".gitignore", ".starterbase/.state/\n");
        place.write(
            ".starterbase/starter.yaml",
            "schema: 1\nvariables:\n  silicon_token: {type: secret, prompt: Token?, default: \"\"}\nfiles:\n  - {from: silicon.yaml.tmpl, to: silicon.yaml}\n",
        );
        place.write(
            ".starterbase/silicon.yaml.tmpl",
            "silicon:\n  id: \"\"\n  token: {{ var.silicon_token | tojson }}\nisi: {}\naccess: {}\nflow: []\n",
        );
        place.git(&["init", "-q", "-b", "main"]);
        place.git(&["config", "user.name", "Test"]);
        place.git(&["config", "user.email", "test@localhost"]);
        place.git(&["config", "commit.gpgsign", "false"]);
        fs::write(
            place.project().join(".git/starter.json"),
            json!({"auth_context": context, "id": "s.test", "api": place.api, "mode": "development"})
                .to_string(),
        )
        .unwrap();
        place.works(&["seed", "--defaults"]);
        place.works(&["commit", "Initialize starter"]);
        place
    }

    fn project(&self) -> PathBuf {
        self.folder.join("project")
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.project().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn private(&self, path: &Path, value: &Value) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, value.to_string()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        }
    }

    fn git(&self, args: &[&str]) -> String {
        local::run_git(self.project(), args).unwrap()
    }

    fn starter(&self, args: &[&str]) -> std::result::Result<String, String> {
        let output = Command::new(env!("CARGO_BIN_EXE_starter"))
            .args(["--starter-backend-url", &self.api])
            .args(args)
            .current_dir(self.project())
            .env("SILICON_HOME", self.folder.join("home"))
            .env("STARTER_NO_DAEMON", "1")
            .env_remove("STARTER_PROFILE")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned()
            + &String::from_utf8_lossy(&output.stderr);
        assert!(!text.contains("7b2e90c4d1f6"), "{text}");
        if output.status.success() {
            Ok(text)
        } else {
            Err(text)
        }
    }

    fn works(&self, args: &[&str]) {
        self.starter(args).unwrap();
    }

    fn requests(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }

    /// Everything in the project, also what Git keeps.
    fn files(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        fn walk(folder: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, files);
                } else {
                    let bytes = fs::read(&path).unwrap();
                    files.insert(path, bytes);
                }
            }
        }
        let mut files = BTreeMap::new();
        walk(&self.project(), &mut files);
        files
    }

    fn refused(&self, args: &[&str]) -> String {
        let (files, requests) = (self.files(), self.requests());
        let problem = self.starter(args).unwrap_err();
        assert!(problem.contains("Nothing was sent: "), "{problem}");
        assert_eq!(self.requests(), requests, "a request was sent");
        assert!(self.files() == files, "the project changed");
        problem
    }

    /// Does what the message says.
    fn follow(&self, problem: &str) {
        let steps: Vec<_> = problem
            .lines()
            .filter_map(|line| line.strip_prefix("  "))
            .collect();
        assert!(steps.len() > 1, "{problem}");
        for step in steps {
            let words: Vec<_> = step.split(' ').collect();
            match words[..] {
                ["git", ref args @ ..] => drop(self.git(args)),
                ["starter", "commit", ..] => match self.starter(&["commit", "Your message"]) {
                    Ok(_) => {}
                    Err(problem) => assert!(problem.contains("nothing to commit"), "{problem}"),
                },
                ["starter", ref args @ ..] => self.works(args),
                _ => panic!("cannot follow {step:?}"),
            }
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn push_checks_first_and_says_how_to_continue() {
    let place = Place::new();
    place.works(&["push"]);
    assert_eq!(place.requests(), 1);

    let token = format!("silicon_token={TOKEN}");
    place.works(&["seed", "--defaults", "--set", &token]);
    // Before a commit, and after it.
    let problem = place.refused(&["push"]);
    assert!(!problem.contains("git reset"), "{problem}");
    place.write("notes.md", "Some work\n");
    place.works(&["commit", "Configure"]);
    let problem = place.refused(&["push"]);
    assert!(problem.contains("--set silicon_token=\n"), "{problem}");
    assert!(problem.contains("  git reset --soft "), "{problem}");
    place.follow(&problem);
    place.works(&["push"]);
    assert!(place.project().join("notes.md").is_file());

    // Only in an older commit.
    place.works(&["seed", "--defaults", "--set", &token]);
    place.works(&["commit", "Configure"]);
    place.works(&["seed", "--defaults", "--set", "silicon_token="]);
    place.works(&["commit", "Take it out"]);
    let problem = place.refused(&["push"]);
    assert!(problem.contains("`silicon.yaml` in commit"), "{problem}");
    place.follow(&problem);
    place.works(&["push"]);
}

#[test]
fn push_checks_the_preview_made_from_the_defaults() {
    let place = Place::new();
    let secret = place.folder.join("secret");
    fs::write(&secret, TOKEN).unwrap();
    let recipe = place.project().join(".starterbase/starter.yaml");
    let text = fs::read_to_string(&recipe).unwrap();
    let default = format!("default: '! cat \"{}\" !>> \"\"'}}", secret.display());
    fs::write(&recipe, text.replace("default: \"\"}", &default)).unwrap();
    place.works(&["commit", "Read the token"]);
    let problem = place.refused(&["push"]);
    assert!(
        problem.contains(
            "with the recipe's defaults, there is a real token or another secret in `silicon.yaml`."
        ),
        "{problem}"
    );
    fs::remove_file(secret).unwrap();
    place.works(&["push"]);
}

#[test]
fn publish_checks_a_new_and_a_saved_publication() {
    let place = Place::new();
    place.works(&["publish", "latest", "1.0"]);
    assert_eq!(place.requests(), 1);

    let token = format!("silicon_token={TOKEN}");
    place.works(&["seed", "--defaults", "--set", &token]);
    place.works(&["commit", "Configure"]);
    let head = place.git(&["rev-parse", "HEAD"]);
    let problem = place.refused(&["publish", "latest", "1.1"]);
    place.refused(&["publish", &head[..8], "1.1"]);

    let binding = local::load_binding(place.project()).unwrap();
    place.private(
        &place.project().join(".git/starter-publication.json"),
        &json!({
            "api": place.api, "context": binding.auth_context, "path": "/api/v1/starters/s.test/publish",
            "key": "a-key", "body": {"selector": "latest", "version": "1.1", "commit": head, "notes": ""},
        }),
    );
    let saved = place.refused(&["publish", "retry"]);
    assert!(saved.contains("starter publish cancel"), "{saved}");
    place.works(&["publish", "cancel"]);
    assert_eq!(place.requests(), 1);
    assert!(place.starter(&["publish", "retry"]).is_err());

    place.follow(&problem);
    place.works(&["push"]);
    place.works(&["publish", "latest", "1.1"]);
    // The old commit stays refused, and this message leaves the history alone.
    let problem = place.refused(&["publish", &head, "1.2"]);
    assert!(problem.contains("publish `latest`"), "{problem}");
    assert!(!problem.contains("git "), "{problem}");
}
