//! A starter that is shared must not contain real credentials. A starter is shared with its whole
//! history, so this looks at every version of every file, and never repeats what it found.
use crate::template;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

type Result<T> = std::result::Result<T, String>;

pub(crate) const SAVED_ANSWERS: &str = ".starterbase/.state contains private answers and must not appear in publishable Git history; create a clean starter from the ingredients without instance state";

/// Silicon Accounts accepts `stk-` and 8 to 32 hexadecimal characters, with or without the prefix.
/// Shorter text (`...`, `none`) cannot be a token, and also occurs in ordinary files by accident.
const SHORTEST: usize = 8;
/// What Starter's sample, `SEED_YAML` and Stemcell's guide write where a token belongs.
const PLACEHOLDERS: [&str; 3] = [
    "placeholder",
    "local-development-token",
    "REPLACE_WITH_YOUR_SILICON_TOKEN",
];

/// What a push sends: `main` with its whole history, and the current `silicon.yaml`.
pub(crate) fn check_main(project: &Path) -> Result<()> {
    match find(project, MAIN, &[project], true)? {
        Some(found) => Err(found.message(project)?),
        None => Ok(()),
    }
}

/// What a release contains: any commit, with its whole history.
pub(crate) fn check_commit(project: &Path, commit: &str) -> Result<()> {
    let Some(found) = find(project, commit, &[project], false)? else {
        return Ok(());
    };
    let main = git(project, &["rev-parse", MAIN], &[])?;
    if String::from_utf8_lossy(&main).trim() == commit {
        return Err(found.message(project)?);
    }
    // The way out is always a better `main`. It can be there already.
    check_main(project)?;
    let place = if found.old {
        found.names()
    } else {
        format!("{} in commit {}", found.names(), short(project, commit)?)
    };
    Err(format!(
        "Nothing was sent: there is a real token or another secret in {place}.\nYour newest commit has none. Push it, and publish `latest`."
    ))
}

/// The preview that a push adds is made from the recipe's defaults, which can read anything on
/// this computer. The history before it is already checked.
pub(crate) fn check_preview(project: &Path, preview: &Path) -> Result<()> {
    match find(preview, "HEAD", &[project, preview], false)? {
        Some(found) => Err(format!(
            "Nothing was sent: with the recipe's defaults, there is a real token or another secret in {}.\nChange that default in `.starterbase/starter.yaml`, so that it is empty or reads nothing private. Commit, and push again.",
            found.names()
        )),
        None => Ok(()),
    }
}

const MAIN: &str = "refs/heads/main";

struct Place {
    /// How a message names it. Never contains the credential itself.
    name: String,
    /// `starter seed` writes this file, and what it holds is a saved answer.
    seeded: bool,
}

struct Found {
    places: Vec<Place>,
    /// Only older commits have it, not the newest files.
    old: bool,
    /// The history has it too, not only the working copy.
    committed: bool,
    /// The newest commit without it.
    clean: Option<String>,
    /// Variables with a real secret answer.
    variables: Vec<String>,
}

impl Found {
    fn names(&self) -> String {
        list(self.places.iter().map(|place| place.name.as_str()))
    }

    fn message(&self, project: &Path) -> Result<String> {
        let mut text = format!(
            "Nothing was sent: there is a real token or another secret in {}.\n",
            self.names()
        );
        text.push_str(match (self.old, self.committed) {
            (true, _) => {
                "Your newest files are fine, but a starter is shared with its whole history. To take it out of your local history:\n"
            }
            (false, true) => "To take it out of your files and your local history:\n",
            (false, false) => "To take it out of your files:\n",
        });
        if self.committed {
            text.push_str(&match &self.clean {
                Some(id) => format!("  git reset --soft {}\n", short(project, id)?),
                None => "  git update-ref -d HEAD\n".into(),
            });
        }
        if !self.old {
            // Files that `starter seed` does not write come first, while the saved answer still
            // says what to look for.
            let by_hand = list(
                self.places
                    .iter()
                    .filter(|place| !place.seeded)
                    .map(|place| place.name.as_str()),
            );
            if !by_hand.is_empty() {
                text.push_str(&format!("  take it out of {by_hand} by hand\n"));
            } else {
                text.push_str("  starter seed --defaults");
                for name in &self.variables {
                    text.push_str(&format!(" --set {name}="));
                }
                text.push('\n');
            }
        }
        text.push_str("  starter commit \"Your message\"\n");
        if self.committed {
            text.push_str(if self.clean.is_some() {
                "The first line joins your later commits into one"
            } else {
                "The first line starts a new history"
            });
            text.push_str(" and keeps your files. ");
        }
        text.push_str("If nothing is left to commit, skip the last one. Then push again.\nIf the secret was ever shared, also get a new one.");
        Ok(text)
    }
}

/// At most three names, so that a message stays short.
fn list<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let mut names: Vec<_> = names.map(str::to_owned).collect();
    if names.len() > 3 {
        let more = names.split_off(3).len();
        names.push(format!("{more} more"));
    }
    match names.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, first)) => format!("{} and {last}", first.join(", ")),
        None => String::new(),
    }
}

fn find(
    project: &Path,
    commit: &str,
    answers: &[&Path],
    working_copy: bool,
) -> Result<Option<Found>> {
    let history = History::read(project, commit)?;
    if history
        .files
        .keys()
        .any(|(path, _)| path.starts_with(".starterbase/.state"))
    {
        return Err(SAVED_ANSWERS.into());
    }
    let mut objects = Objects::open(project)?;

    // The recipes come first: they say which answers are secret, and which source becomes which file.
    let mut recipes = Recipes::default();
    for project in answers {
        match fs::read(project.join(".starterbase/starter.yaml")) {
            Ok(bytes) => recipes.add(&String::from_utf8_lossy(&bytes), true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("cannot read .starterbase/starter.yaml: {error}")),
        }
    }
    let mut seen = HashSet::new();
    for (path, id) in history.files.keys() {
        if is_recipe(path) && !id.is_empty() && seen.insert(id) {
            recipes.add(&String::from_utf8_lossy(&objects.read(id)?), false);
        }
    }
    let mut secrets = Secrets::default();
    for project in answers {
        secrets.add_answers(project, &recipes)?;
    }

    let mut bad_files: BTreeMap<(&str, &str), bool> = BTreeMap::new();
    let mut bad_commits: HashSet<&str> = HashSet::new();
    let mut by_object: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (path, id) in history.files.keys() {
        by_object.entry(id).or_default().push(path);
    }
    for (id, paths) in by_object {
        // A submodule has no content here, only a name.
        let bytes = if id.is_empty() {
            Vec::new()
        } else {
            objects.read(id)?
        };
        let saved = secrets.saved_in(&bytes);
        let anywhere = saved || has_token(&bytes);
        let mut kinds: Vec<(Kind, bool)> = Vec::new();
        for path in paths {
            let mut in_its_place = || {
                let kind = recipes.kind(path);
                match kinds.iter().find(|(known, _)| *known == kind) {
                    Some((_, result)) => *result,
                    None => {
                        let result = kind.has_literal(&String::from_utf8_lossy(&bytes));
                        kinds.push((kind, result));
                        result
                    }
                }
            };
            if anywhere || secrets.in_text(path) || in_its_place() {
                bad_files.insert((path, id), saved);
                bad_commits.extend(
                    history.files[&(path.to_owned(), id.to_owned())]
                        .iter()
                        .map(|index| history.commits[*index].id.as_str()),
                );
            }
        }
    }
    for commit in &history.commits {
        if secrets.in_text(&commit_text(&objects.read(&commit.id)?)) {
            bad_commits.insert(&commit.id);
        }
    }

    let generated = generated(project);
    let name = |path: &str| {
        if secrets.in_text(path) {
            "the name of a file".to_owned()
        } else {
            // A file name can contain anything, also what a terminal would act on.
            format!("`{}`", path.replace(char::is_control, "?"))
        }
    };
    let place = |path: &str, saved: bool| Place {
        name: name(path),
        seeded: saved && generated.contains(path),
    };
    let mut places = Vec::new();
    for entry in fields(&git(
        project,
        &["ls-tree", "-r", "-z", "--full-tree", &history.commits[0].id],
        &[],
    )?) {
        let (entry, path) = entry.split_once('\t').ok_or("cannot read the Git tree")?;
        let id = entry.rsplit(' ').next().unwrap_or_default();
        if let Some(saved) = bad_files
            .get(&(path, id))
            .or_else(|| bad_files.get(&(path, "")))
        {
            places.push(place(path, *saved));
        }
    }
    if working_copy
        && !places.iter().any(|place| place.name == "`silicon.yaml`")
        && let Ok(bytes) = fs::read(project.join("silicon.yaml"))
    {
        let saved = secrets.saved_in(&bytes);
        if saved
            || has_token(&bytes)
            || Kind::of("silicon.yaml").has_literal(&String::from_utf8_lossy(&bytes))
        {
            places.push(place("silicon.yaml", saved));
        }
    }

    let old = places.is_empty();
    if old {
        // Newest first, so this is the last commit that brought it in.
        let Some((index, commit)) = history
            .commits
            .iter()
            .enumerate()
            .find(|(_, commit)| bad_commits.contains(commit.id.as_str()))
        else {
            return Ok(None);
        };
        let short = short(project, &commit.id)?;
        let file = bad_files.keys().find(|(path, id)| {
            history.files[&((*path).to_owned(), (*id).to_owned())].contains(&index)
        });
        places.push(Place {
            name: match file {
                Some((path, _)) => format!("{} in commit {short}", name(path)),
                None => format!("the message of commit {short}"),
            },
            seeded: false,
        });
    }
    Ok(Some(Found {
        places,
        old,
        committed: !bad_commits.is_empty(),
        clean: history.newest_without(&bad_commits),
        variables: secrets.variables,
    }))
}

fn commit_text(bytes: &[u8]) -> String {
    // Its own tree and parents are hexadecimal too, and never a credential.
    let text = String::from_utf8_lossy(bytes);
    text.lines()
        .skip_while(|line| line.starts_with("tree ") || line.starts_with("parent "))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The files that `starter seed` writes.
fn generated(project: &Path) -> HashSet<String> {
    state(project)
        .ok()
        .flatten()
        .and_then(|state| serde_json::from_value(state.get("generated")?.clone()).ok())
        .unwrap_or_default()
}

/// Read here, not with `seed::load_state`, whose parser errors can quote an answer.
fn state(project: &Path) -> Result<Option<Value>> {
    let path = project.join(".starterbase/.state/state.json");
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| format!("cannot read the saved answers in {}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("cannot read {}: {error}", path.display())),
    }
}

// ---------- What is a credential ----------

#[derive(Default)]
struct Secrets {
    variables: Vec<String>,
    spellings: BTreeSet<String>,
}

impl Secrets {
    fn add_answers(&mut self, project: &Path, recipes: &Recipes) -> Result<()> {
        let Some(state) = state(project)? else {
            return Ok(());
        };
        let answers = state["answers"]
            .as_object()
            .ok_or("cannot read the saved answers in .starterbase/.state/state.json")?;
        for (name, answer) in answers {
            // An answer that no recipe describes could be anything, so it counts too.
            if recipes.types.get(name).is_some_and(|secret| !secret) {
                continue;
            }
            let Some(answer) = answer.as_str() else {
                continue;
            };
            let spellings = spellings(answer);
            if !spellings.is_empty() {
                self.spellings.extend(spellings);
                if recipes.current.contains(name) && !self.variables.contains(name) {
                    self.variables.push(name.clone());
                }
            }
        }
        Ok(())
    }

    fn saved_in(&self, bytes: &[u8]) -> bool {
        self.spellings
            .iter()
            .any(|secret| contains(bytes, secret.as_bytes()))
    }

    fn in_text(&self, text: &str) -> bool {
        self.saved_in(text.as_bytes()) || has_token(text.as_bytes())
    }
}

/// The ways a recipe can write an answer into a file. Most answers have only one.
fn spellings(answer: &str) -> BTreeSet<String> {
    // Indentation changes a value of several lines, such as a private key. Its longest line stays.
    let line = answer
        .lines()
        .map(str::trim)
        .max_by_key(|line| line.len())
        .unwrap_or_default();
    let mut found = BTreeSet::new();
    if harmless(line) {
        return found;
    }
    found.insert(without_prefix(line).to_owned());
    // Twice, for a quoted string inside another one: `token: "{\"...\"}"`.
    for _ in 0..2 {
        for text in found.clone() {
            let json = Value::String(text.clone()).to_string();
            let json = json[1..json.len() - 1].to_owned();
            // Jinja's `tojson` also escapes these four.
            let html = json
                .replace('<', "\\u003c")
                .replace('>', "\\u003e")
                .replace('&', "\\u0026")
                .replace('\'', "\\u0027");
            found.extend([json, html, text.replace('\'', "''")]);
        }
    }
    found
}

fn contains(bytes: &[u8], text: &[u8]) -> bool {
    let mut rest = bytes;
    while let Some(start) = rest.iter().position(|byte| *byte == text[0]) {
        if rest[start..].starts_with(text) {
            return true;
        }
        rest = &rest[start + 1..];
    }
    false
}

fn without_prefix(text: &str) -> &str {
    match text.get(..4) {
        Some(prefix) if prefix.eq_ignore_ascii_case("stk-") => &text[4..],
        _ => text,
    }
}

/// Text that is written where a credential belongs, but cannot be one.
fn harmless(text: &str) -> bool {
    let text = without_prefix(text.trim());
    text.chars().count() < SHORTEST || PLACEHOLDERS.contains(&text) || example(text.as_bytes())
}

/// The numbers that documentation uses, such as `0123456789ab`, `ffffffffffff` and `deadbeef`.
fn example(text: &[u8]) -> bool {
    let text = String::from_utf8_lossy(text).to_ascii_lowercase();
    text == "deadbeef"
        || text.as_bytes().windows(2).all(|pair| pair[0] == pair[1])
        || "0123456789abcdef".repeat(3).contains(&text)
        || "0123456789".repeat(5).contains(&text)
}

/// A silicon's token anywhere in a file. What follows the token does not matter: in a database or
/// a compiled file the next value can start right after it.
fn has_token(bytes: &[u8]) -> bool {
    let mut start = 0;
    while let Some(dash) = bytes[start..].iter().position(|byte| *byte == b'-') {
        let dash = start + dash;
        start = dash + 1;
        if dash >= 3 && bytes[dash - 3..dash].eq_ignore_ascii_case(b"stk") {
            let hex = &bytes[start..];
            let length = hex.iter().take_while(|b| b.is_ascii_hexdigit()).count();
            if length >= SHORTEST && !example(&hex[..length]) {
                return true;
            }
        }
    }
    false
}

/// Whether `value`, written where a credential belongs, is one itself. Text that reads it from
/// somewhere else (`! command`, `{env.TOKEN}`) is not, but its literal fallback is.
fn literal(value: &str) -> bool {
    template::candidates(value).iter().any(|text| {
        let text = text.trim();
        if let Some(command) = text.strip_prefix('!') {
            // `!!str abc` is a YAML tag in front of a literal, not a command.
            return command.trim_start().starts_with('!');
        }
        if let Some(value) = template::quoted(text) {
            return literal(&value);
        }
        match template::expressions(text) {
            Some((outside, inside)) if !inside.is_empty() => {
                token_shaped(outside.trim())
                    || inside.iter().any(|source| expression(source, false))
            }
            _ => !harmless(text),
        }
    })
}

/// Bare hexadecimal text of the right length.
fn token_shaped(text: &str) -> bool {
    let text = without_prefix(text);
    (SHORTEST..=32).contains(&text.len())
        && text.bytes().all(|byte| byte.is_ascii_hexdigit())
        && !harmless(text)
}

/// Whether an expression (CEL, Jinja or a `.silicon` file) has a credential written in it. Text in
/// an index or a call, such as `env["SILICON_TOKEN"]`, is a name, unless it looks like a token.
/// `line` ends the expression where a `.silicon` line ends.
fn expression(source: &str, line: bool) -> bool {
    let is_word = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-');
    let bytes = source.as_bytes();
    let mut names = Vec::new(); // for each open bracket: does its text name something?
    let (mut i, mut word) = (0, 0..0);
    while i < bytes.len() {
        match bytes[i] {
            quote @ (b'"' | b'\'') => {
                let size = if bytes[i..].starts_with(&[quote; 3]) {
                    3
                } else {
                    1
                };
                let start = i + size;
                let mut end = start;
                while end < bytes.len() && !bytes[end..].starts_with(&[quote; 3][..size]) {
                    end += if bytes[end] == b'\\' { 2 } else { 1 };
                }
                let end = end.min(bytes.len());
                let text = source.get(start..end).unwrap_or(source);
                let before = source[..i].trim_end();
                let compared = before.ends_with("==") || before.ends_with("!=");
                let name = names.last() == Some(&true)
                    || compared
                    // f"{...}" reads its value from somewhere else.
                    || word.end == i && source[word.clone()].eq_ignore_ascii_case("f") && text.contains('{');
                if if name {
                    token_shaped(text)
                } else {
                    !harmless(text)
                } {
                    return true;
                }
                i = end + size;
                continue;
            }
            b'(' | b'[' | b'{' => {
                let called = &source[word.clone()];
                let name = word.end == i && !called.is_empty()
                    || i > 0 && matches!(bytes[i - 1], b')' | b']');
                // Jinja's `default("...")` is a fallback, not a name.
                let fallback = matches!(called, "default" | "d");
                names.push(name && !fallback || !name && names.last() == Some(&true));
            }
            b')' | b']' | b'}' => {
                names.pop();
            }
            b'#' | b'\n' if line && names.is_empty() => return false,
            byte if is_word(byte) => {
                let start = i;
                while i < bytes.len() && is_word(bytes[i]) {
                    i += 1;
                }
                word = start..i;
                if token_shaped(&source[start..i]) {
                    return true;
                }
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    false
}

// ---------- The files that have a place for a credential ----------

#[derive(Clone, Copy, PartialEq)]
enum Format {
    /// `silicon.yaml`: `silicon.token`.
    Yaml,
    /// `*.silicon`: the line `token = ...`.
    Silicon,
    /// `starter.yaml`: the default of a secret variable.
    Recipe,
    Other,
}

#[derive(Clone, Copy, PartialEq)]
struct Kind {
    format: Format,
    jinja: bool,
}

fn is_recipe(path: &str) -> bool {
    path == ".starterbase/starter.yaml" || path.ends_with("/.starterbase/starter.yaml")
}

impl Kind {
    fn of(path: &str) -> Self {
        let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
        let source = name.strip_suffix(".tmpl");
        let name = source.unwrap_or(&name);
        Self {
            format: if is_recipe(path) {
                Format::Recipe
            } else if matches!(name, "silicon.yaml" | "silicon.yml") {
                Format::Yaml
            } else if name.ends_with(".silicon") {
                Format::Silicon
            } else {
                Format::Other
            },
            jinja: source.is_some(),
        }
    }

    fn has_literal(self, text: &str) -> bool {
        let text = &if self.jinja {
            without_jinja(text)
        } else {
            text.to_owned()
        };
        match self.format {
            Format::Yaml => match yaml(text) {
                Some(document) => match document.get("silicon").map(|silicon| silicon.get("token"))
                {
                    Some(Some(serde_yaml::Value::String(token))) => literal(token),
                    None | Some(None | Some(serde_yaml::Value::Null)) => false,
                    // Digits alone become a number, which does not look like what was written.
                    Some(Some(_)) => written(text, "token").iter().any(|field| literal(&field.2)),
                },
                None => {
                    let text = without_jinja(text);
                    written(&text, "token")
                        .iter()
                        .any(|field| literal(&field.2))
                }
            },
            Format::Silicon => silicon_token(text),
            Format::Recipe => Recipes::secret_defaults(text)
                .iter()
                .any(|default| literal(default)),
            Format::Other => false,
        }
    }
}

#[derive(Default)]
struct Recipes {
    /// Every variable that some version of the recipe describes, and whether one calls it secret.
    types: HashMap<String, bool>,
    /// The variables that `starter seed` knows now.
    current: HashSet<String>,
    /// Sources that a recipe turns into a file with a place for a credential.
    sources: HashMap<String, Format>,
}

impl Recipes {
    fn add(&mut self, text: &str, current: bool) {
        let Some(recipe) = yaml(text) else {
            return;
        };
        if let Some(variables) = recipe.get("variables").and_then(|v| v.as_mapping()) {
            for (name, variable) in variables {
                if let Some(name) = name.as_str() {
                    let secret = variable.get("type").and_then(|v| v.as_str()) == Some("secret");
                    *self.types.entry(name.to_owned()).or_default() |= secret;
                    if current {
                        self.current.insert(name.to_owned());
                    }
                }
            }
        }
        for file in recipe
            .get("files")
            .and_then(|v| v.as_sequence())
            .into_iter()
            .flatten()
        {
            if let (Some(from), Some(to)) = (
                file.get("from").and_then(|v| v.as_str()),
                file.get("to").and_then(|v| v.as_str()),
            ) {
                let format = Kind::of(to).format;
                if format != Format::Other {
                    self.sources.insert(format!(".starterbase/{from}"), format);
                }
            }
        }
    }

    fn kind(&self, path: &str) -> Kind {
        let mut kind = Kind::of(path);
        if kind.format == Format::Other
            && let Some(format) = self.sources.get(path)
        {
            kind.format = *format;
        }
        kind
    }

    fn secret_defaults(text: &str) -> Vec<String> {
        if let Some(recipe) = yaml(text) {
            let variables = recipe.get("variables").and_then(|v| v.as_mapping());
            return variables
                .into_iter()
                .flat_map(|variables| variables.values())
                .filter(|variable| variable.get("type").and_then(|v| v.as_str()) == Some("secret"))
                .filter_map(|variable| match variable.get("default")? {
                    serde_yaml::Value::Null => None,
                    serde_yaml::Value::String(default) => Some(default.clone()),
                    default => serde_yaml::to_string(default).ok(),
                })
                .collect();
        }
        // A recipe that cannot be read: `default` in the same block as `type: secret`.
        let lines: Vec<_> = text.lines().collect();
        let types = written(text, "type");
        written(text, "default")
            .into_iter()
            .filter(|(line, indent, _)| {
                types.iter().any(|(other, other_indent, kind)| {
                    let between = &lines[*line.min(other)..=*line.max(other)];
                    kind == "secret"
                        && indent == other_indent
                        && between
                            .iter()
                            .all(|l| l.trim().is_empty() || indentation(l) >= *indent)
                })
            })
            .map(|(_, _, default)| default)
            .collect()
    }
}

fn yaml(text: &str) -> Option<serde_yaml::Value> {
    let mut document = template::parse_yaml(text).ok()?;
    document.apply_merge().ok()?;
    // Anything else cannot be a file that worked, so the caller reads it line by line.
    (document.is_mapping() || document.is_null()).then_some(document)
}

fn indentation(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '-']).len()
}

/// Every `key: value` in text that YAML cannot read as a whole: its line, indentation and value.
fn written(text: &str, key: &str) -> Vec<(usize, usize, String)> {
    let lines: Vec<_> = text.lines().collect();
    let mut found = Vec::new();
    for (number, line) in lines.iter().enumerate() {
        for (start, _) in line.match_indices(key) {
            let before = line[..start].trim_end_matches(['"', '\'']);
            let before = before.trim_start_matches([' ', '\t', '-']).trim_end();
            let flow = before.ends_with(['{', ',']);
            let after = line[start + key.len()..].trim_start_matches(['"', '\'']);
            let Some(raw) = after.trim_start().strip_prefix(':') else {
                continue;
            };
            if !flow && !before.is_empty() || before.starts_with('#') {
                continue;
            }
            let indent = indentation(line);
            // The value can continue on the lines that are indented more.
            let mut value = format!("{key}:{raw}");
            for next in &lines[number + 1..] {
                if !next.trim().is_empty() && indentation(next) <= indent {
                    break;
                }
                value.push('\n');
                value.push_str(next);
            }
            let mut read = None;
            if flow {
                // Cut at the bracket that closes this collection.
                read = value
                    .match_indices('}')
                    .find_map(|(end, _)| yaml(&format!("{{{}", &value[..=end])));
            } else if let Some(document) = yaml(&value) {
                read = Some(document);
            }
            let value = match read.as_ref().and_then(|document| document.get(key)) {
                Some(serde_yaml::Value::String(value)) => value.as_str(),
                Some(serde_yaml::Value::Null) => "",
                _ => raw,
            };
            // The comma can belong to a collection that starts on an earlier line.
            let value = value.trim().trim_end_matches(',');
            found.push((number, indent, value.to_owned()));
        }
    }
    found
}

/// Whether a `.silicon` file has a token in its `token = ...` line.
fn silicon_token(text: &str) -> bool {
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        if let Some(value) = line
            .strip_prefix("token")
            .and_then(|rest| rest.trim_start().strip_prefix('='))
        {
            // Text in triple quotes and brackets can continue on the next lines.
            let value = &text[start + line.len() - value.len()..];
            let value = value.trim_start_matches([' ', '\t']);
            if !value.starts_with(['!', '=']) && expression(value, true) {
                return true;
            }
        }
        start += line.len();
    }
    false
}

/// A template as its own text: what an answer fills in is empty, and a literal in an expression
/// stays a literal.
fn without_jinja(text: &str) -> String {
    let mut result = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('{') {
        let close = match rest.as_bytes().get(start + 1) {
            Some(b'{') => "}}",
            Some(b'%') => "%}",
            Some(b'#') => "#}",
            _ => "",
        };
        let end = (!close.is_empty())
            .then(|| rest[start + 2..].find(close))
            .flatten();
        let Some(length) = end else {
            result.push_str(&rest[..=start]);
            rest = &rest[start + 1..];
            continue;
        };
        result.push_str(&rest[..start]);
        if close == "}}" && expression(&rest[start + 2..start + 2 + length], false) {
            result.push_str("a-literal-value");
        }
        rest = &rest[start + 2 + length + 2..];
    }
    result + rest
}

// ---------- Git ----------

struct Commit {
    id: String,
    parents: Vec<usize>,
}

struct History {
    /// Newest first: a commit always comes before its parents.
    commits: Vec<Commit>,
    /// Each version of each file (its path and object), and the commits that brought it in.
    files: BTreeMap<(String, String), Vec<usize>>,
}

impl History {
    fn read(project: &Path, commit: &str) -> Result<Self> {
        let listed = git(
            project,
            &["rev-list", "--topo-order", "--parents", commit, "--"],
            &[],
        )?;
        let listed = String::from_utf8_lossy(&listed);
        let index: HashMap<_, _> = listed
            .lines()
            .enumerate()
            .filter_map(|(index, line)| Some((line.split(' ').next()?, index)))
            .collect();
        let commits: Vec<_> = listed
            .lines()
            .map(|line| {
                let mut ids = line.split(' ');
                Commit {
                    id: ids.next().unwrap_or_default().to_owned(),
                    parents: ids.filter_map(|id| index.get(id).copied()).collect(),
                }
            })
            .collect();
        if commits.is_empty() {
            return Err("cannot read the Git history".into());
        }
        // Every version of a file is a difference to at least one parent, or to nothing.
        let ids: String = commits.iter().map(|c| format!("{}\n", c.id)).collect();
        let changes = git(
            project,
            &[
                "diff-tree",
                "--stdin",
                "--root",
                "-m",
                "-r",
                "-z",
                "--raw",
                "--no-abbrev",
                "--no-renames",
            ],
            ids.as_bytes(),
        )?;
        let mut files: BTreeMap<_, Vec<usize>> = BTreeMap::new();
        let mut current = None;
        let mut fields = fields(&changes).into_iter();
        while let Some(field) = fields.next() {
            let Some(change) = field.strip_prefix(':') else {
                current = index.get(field.as_str()).copied();
                continue;
            };
            let path = fields.next().ok_or("cannot read the Git history")?;
            let commit = current.ok_or("cannot read the Git history")?;
            // :<old mode> <new mode> <old object> <new object> <status>
            let mut change = change.split(' ').skip(1);
            let (mode, id) = (change.next(), change.nth(1));
            let (Some(mode), Some(id)) = (mode, id) else {
                return Err("cannot read the Git history".into());
            };
            let id = match mode {
                "000000" => continue, // removed
                "160000" => "",       // a submodule, which has no object here
                _ => id,
            };
            let commits = files.entry((path, id.to_owned())).or_default();
            if commits.last() != Some(&commit) {
                commits.push(commit);
            }
        }
        Ok(Self { commits, files })
    }

    /// The newest first parent where neither it nor anything before it is in `bad`.
    fn newest_without(&self, bad: &HashSet<&str>) -> Option<String> {
        let mut reaches = vec![false; self.commits.len()];
        for (index, commit) in self.commits.iter().enumerate().rev() {
            reaches[index] =
                bad.contains(commit.id.as_str()) || commit.parents.iter().any(|p| reaches[*p]);
        }
        let mut index = 0;
        while reaches[index] {
            index = *self.commits[index].parents.first()?;
        }
        Some(self.commits[index].id.clone())
    }
}

/// One `git cat-file` that hands out any number of objects.
struct Objects {
    process: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Objects {
    fn open(project: &Path) -> Result<Self> {
        let mut process = command(project, &["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("could not execute git: {error}"))?;
        Ok(Self {
            input: process.stdin.take().unwrap(),
            output: BufReader::new(process.stdout.take().unwrap()),
            process,
        })
    }

    fn read(&mut self, id: &str) -> Result<Vec<u8>> {
        (|| {
            writeln!(self.input, "{id}").ok()?;
            let mut header = String::new();
            self.output.read_line(&mut header).ok()?;
            // <object> <type> <size>, or <object> missing
            let size: usize = header.split_whitespace().nth(2)?.parse().ok()?;
            let mut bytes = Vec::new();
            let read = (&mut self.output)
                .take(size as u64 + 1)
                .read_to_end(&mut bytes)
                .ok()?;
            bytes.pop();
            (read == size + 1).then_some(bytes)
        })()
        .ok_or_else(|| format!("cannot read {id} from the Git history"))
    }
}

impl Drop for Objects {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn command(project: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    // A replaced object hides the original, but a bundle still contains the original.
    command
        .args(args)
        .current_dir(project)
        .env("GIT_NO_REPLACE_OBJECTS", "1");
    command
}

fn git(project: &Path, args: &[&str], input: &[u8]) -> Result<Vec<u8>> {
    let mut process = command(project, args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("could not execute git: {error}"))?;
    let mut stdin = process.stdin.take().unwrap();
    let output = std::thread::scope(|scope| {
        scope.spawn(move || stdin.write_all(input));
        process.wait_with_output()
    })
    .map_err(|error| format!("could not execute git: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "cannot check the Git history: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output.stdout)
}

fn short(project: &Path, id: &str) -> Result<String> {
    let id = git(project, &["rev-parse", "--short", id], &[])?;
    Ok(String::from_utf8_lossy(&id).trim().to_owned())
}

fn fields(output: &[u8]) -> Vec<String> {
    output
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty())
        .map(|field| String::from_utf8_lossy(field).into_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made up. No silicon has these.
    const TOKEN: &str = "stk-7b2e90c4d1f6";
    const HEX: &str = "7b2e90c4d1f6";
    /// A line that makes the whole file unreadable.
    const BROKEN: &str = "broken: ]\n";

    fn found(path: &str, text: &str) -> bool {
        Kind::of(path).has_literal(text)
    }

    #[test]
    fn a_literal_token_in_silicon_yaml_is_found_however_it_is_written() {
        for token in [
            "TOKEN",
            "\"TOKEN\"  # mine",
            "'TOKEN'",
            "&mine TOKEN",
            "|\n    TOKEN",
            ">-\n    TOKEN",
            "\n    TOKEN",
            "'{\"TOKEN\"}'",
            "\"{\\\"TOKEN\\\"}\"",
            "'{env.SILICON_TOKEN} !>> \"TOKEN\"'",
            "! cat token.txt !>> TOKEN",
            "! cat token.txt !>> \"TOKEN\"",
            "'{has(env.T) ? env.T : \"TOKEN\"}'",
            "'{string(\"TOKEN\")}'",
            "!!str TOKEN",
        ] {
            for value in [TOKEN, HEX, "a-password-of-someone"] {
                if token.contains("string(") && value.len() > 16 {
                    continue; // text in a call is a name, unless it looks like a token
                }
                let text = format!("silicon:\n  token: {token}\n").replace("TOKEN", value);
                let text = text.replace(&format!("SILICON_{value}"), "SILICON_TOKEN");
                assert!(found("silicon.yaml", &text), "{text}");
            }
        }
        for text in [
            "silicon: {id: si:a, token: 7b2e90c4d1f6}\n",
            "{\"silicon\": {\"token\": \"7b2e90c4d1f6\"}}\n",
            "base: &base\n  token: 7b2e90c4d1f6\nsilicon:\n  <<: *base\n",
            "silicon:\n  token: 48151623421234\n",
        ] {
            assert!(yaml(text).is_some(), "{text}");
            assert!(found("silicon.yaml", text), "{text}");
        }
        for text in [
            "silicon:\n  token: 7b2e90c4d1f6\n  token: \"\"\n",
            "silicon:\n  id: [\n  token: '7b2e90c4d1f6'\n",
            "broken: ]\nsilicon: {id: x, \"token\": \"7b2e90c4d1f6\"}\n",
            "broken: ]\nsilicon: {\n  id: x,\n  token: 7b2e90c4d1f6,\n}\n",
            "broken: ]\nsilicon:\n  token: |\n    7b2e90c4d1f6\n",
            "silicon:\n\ttoken: 7b2e90c4d1f6\n",
        ] {
            assert!(yaml(text).is_none(), "{text}");
            assert!(found("silicon.yaml", text), "{text}");
        }
    }

    #[test]
    fn an_empty_token_a_placeholder_and_a_reference_are_fine() {
        assert!(!found("silicon.yaml", crate::SEED_YAML));
        for token in [
            "",
            "~",
            "null",
            "\"\"",
            "''",
            "...",
            "placeholder",
            "\"placeholder\"  # nothing",
            "local-development-token",
            "stk-...",
            "stk-0123456789ab",
            "stk-xxxxxxxxxxxx",
            "\"{\\\"\\\"}\"",
            "'{\"placeholder\"}'",
            "'{env.SILICON_TOKEN}'",
            "'{env[\"SILICON_TOKEN\"]}'",
            "'{env[\"SILICON_TOKEN\"]} !>> \"\"'",
            "'{env.SILICON_MODE == \"production\" ? env.TOKEN : \"\"}'",
            "! cat ~/.silicon-token",
            "! cat ~/.silicon-token !>> \"\"",
            "! jq -r .stk ~/.config/silicon/credentials.json !>> placeholder",
            "{{ var.silicon_token }}",
            "\"{{ var.silicon_token }}\"",
        ] {
            let text = format!("silicon:\n  id: si:a\n  token: {token}\nisi: {{}}\n");
            assert!(!found("silicon.yaml", &text), "{text}");
            let text = format!("{BROKEN}{text}");
            assert!(yaml(&text).is_none(), "{text}");
            assert!(!found("silicon.yaml", &text), "{text}");
        }
        for silicon in [
            "{id: x, token: \"\", timezone: UTC}",
            "{id: x, token: placeholder}",
            "{\n  id: x,\n  token: \"placeholder\",\n}",
        ] {
            let text = format!("{BROKEN}silicon: {silicon}\n");
            assert!(!found("silicon.yaml", &text), "{text}");
        }
        for text in [
            "",
            "silicon: {}\n",
            "silicon:\n",
            "isi:\n  token: nothing here\n",
        ] {
            assert!(!found("silicon.yaml", text), "{text}");
        }
    }

    #[test]
    fn templates_are_read_without_their_answers() {
        for token in [
            "{{ var.silicon_token | tojson }}",
            "{{ ('{' ~ (var.silicon_token | tojson) ~ '}') | tojson }}",
            "{{ value(var.silicon_token) }}",
            "'{\"{{ var[\"silicon_token\"] }}\"}'",
            "{% if var.a %}{{ var.a }}{{ var.b }}{% else %}\"\"{% endif %}",
        ] {
            let text = format!("{{# note #}}\nsilicon:\n  token: {token}\n");
            assert!(!found(".starterbase/silicon.yaml.tmpl", &text), "{text}");
        }
        for token in [
            "7b2e90c4d1f6",
            "{{ '7b2e90c4d1f6' | tojson }}",
            "{{ var.silicon_token or \"a-password-of-someone\" }}",
            "{{ var.silicon_token | default(\"a-password-of-someone\") }}",
            "{% if var.a %}\"7b2e90c4d1f6\"{% else %}\"\"{% endif %}",
        ] {
            let text = format!("silicon:\n  token: {token}\n{{% if var.b %}}\n{{% endif %}}\n");
            assert!(found(".starterbase/silicon.yaml.tmpl", &text), "{text}");
        }
    }

    #[test]
    fn the_token_line_of_a_silicon_file() {
        for token in [
            "\"7b2e90c4d1f6\"",
            "'a-password-of-someone'  # mine",
            "\"\"\"7b2e90c4d1f6\"\"\"",
            "7b2e90c4d1f6",
            "[\n    \"7b2e90c4d1f6\"][0]",
            "secret or \"7b2e90c4d1f6\"",
        ] {
            let text = format!("id = \"si:a\"\ntoken = {token}\napps = [dm]\n");
            assert!(found("a.silicon", &text), "{text}");
        }
        for token in [
            "\"\"   # empty: the runtime reads \"$SI_<HANDLE>_TOKEN\" instead",
            "\"...\"",
            "! jq -r .stk ~/.config/silicon/si-a/credentials.json",
            "f\"{secrets.silicon_token}\"",
            "secrets[\"silicon_token\"]",
            "{{ var.silicon_token | tojson }}  # \"see the guide\"",
        ] {
            let text = format!(
                "id = \"si:a\"\ntoken = {token}\napps = [dm]\non ting.dm.new:\n    token = \"not a setting\"\n"
            );
            assert!(!found(".starterbase/a.silicon.tmpl", &text), "{text}");
        }
    }

    #[test]
    fn the_default_of_a_secret_variable() {
        let recipe = |default: &str| {
            format!(
                "schema: 1\nvariables:\n  purpose:\n    type: string\n    default: Help the whole team.\n  key:\n    type: secret\n    default: {default}\n"
            )
        };
        for (default, literal) in [
            ("\"\"", false),
            ("placeholder", false),
            ("! cat ~/.key !>> \"\"", false),
            ("'{var.purpose} !>> \"\"'", false),
            ("a-password-of-someone", true),
            ("! cat ~/.key !>> \"a-password-of-someone\"", true),
        ] {
            let text = recipe(default);
            assert_eq!(found(".starterbase/starter.yaml", &text), literal, "{text}");
            let unreadable = format!("{BROKEN}{text}");
            assert!(yaml(&unreadable).is_none());
            assert_eq!(
                found(".starterbase/starter.yaml", &unreadable),
                literal,
                "{unreadable}"
            );
        }
    }

    #[test]
    fn the_shape_of_a_token() {
        for text in [
            "stk-7b2e90c4d1f6",
            "x STK-7B2E90C4 y",
            "\\nstk-7b2e90c4d1f6\\n",
            "stk-7b2e90c4d1f6si:scout",
            "a-b stk-stk-7b2e90c4",
        ] {
            assert!(has_token(text.as_bytes()), "{text}");
        }
        for text in [
            "stk-0123456789ab",
            "stk-0123456789abcdef0123456789abcdef",
            "stk-ffffffffffff",
            "stk-deadbeef",
            "stk-...",
            "stk-7b2e90c",
            "--stk-stdin",
            "desk-feedback",
            "stk-",
            "-",
        ] {
            assert!(!has_token(text.as_bytes()), "{text}");
        }
    }

    #[test]
    fn an_answer_as_recipes_write_it() {
        let answer = r#"it's "a\b" & <more>"#;
        let json = serde_json::to_string(answer).unwrap();
        for text in [
            answer.to_owned(),
            json.clone(),
            json.replace('&', "\\u0026")
                .replace('<', "\\u003c")
                .replace('>', "\\u003e")
                .replace('\'', "\\u0027"),
            serde_json::to_string(&format!("{{{json}}}")).unwrap(),
            format!("'{{{}}}'", json.replace('\'', "''")),
        ] {
            let secrets = Secrets {
                spellings: spellings(answer),
                ..Default::default()
            };
            assert!(
                secrets.saved_in(format!("x: {text}\n").as_bytes()),
                "{text}"
            );
        }
        assert!(
            spellings("-----BEGIN KEY-----\n  c29tZSBtYWRlIHVwIGJ5dGVz\n-----END KEY-----\n")
                .contains("c29tZSBtYWRlIHVwIGJ5dGVz")
        );
        for harmless in ["", " ", "yes", "placeholder", "...", "stk-0123456789ab"] {
            assert!(spellings(harmless).is_empty(), "{harmless}");
        }
    }
}
