use base64::{Engine, engine::general_purpose::STANDARD as B64};
use clap::Args;
use reqwest::Method;
use serde_json::json;
use silicon_starter_core::{
    blocks::{self, BlockKind},
    local,
};
use std::{fs, path::Path};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Args, Default)]
pub struct PublishOptions {
    /// Retry the saved block bytes and metadata in this profile.
    #[arg(long, conflicts_with = "cancel")]
    retry: bool,
    /// Discard only the local pending retry; never deletes a published block.
    #[arg(long, conflicts_with = "retry")]
    cancel: bool,
    /// Publish gene Markdown directly, instead of reading a file.
    #[arg(long)]
    text: Option<String>,
    #[arg(long, value_parser = ["public", "private"])]
    visibility: Option<String>,
    #[arg(long)]
    name: Option<String>,
    #[arg(long)]
    description: Option<String>,
}

pub fn is_block(id: &str) -> bool {
    [
        "g:",
        "i:",
        "f:",
        "g.",
        "i.",
        "f.",
        "gene:",
        "isi:",
        "function:",
    ]
    .iter()
    .any(|prefix| id.starts_with(prefix))
}

pub async fn publish(
    api: &str,
    id: &str,
    file: Option<&str>,
    options: &PublishOptions,
) -> Result<()> {
    let (kind, name) = blocks::parse_id(id)?;
    let snapshot = super::session::current()?;
    let _lock = snapshot.selection.lock().await?;
    let context = snapshot.binding();
    let receipt_path = snapshot.selection.dir.join("block-publication.json");
    let pending = super::session::read_private(&receipt_path)?
        .map(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes))
        .transpose()?;
    if let Some(receipt) = &pending
        && (receipt["api"] != api
            || blocks::parse_id(receipt["body"]["id"].as_str().unwrap_or_default())
                != Ok((kind, name))
            || !options.cancel && receipt["context"] != serde_json::to_value(&context)?)
    {
        return Err(
            "Select the original API and block ID; retries also require the original account."
                .into(),
        );
    }
    if options.cancel {
        super::session::remove(&receipt_path)?;
        println!("Local block retry discarded; a completed publication is unchanged.");
        return Ok(());
    }
    if snapshot.saved.is_none() {
        return Err("publishing requires a saved login".into());
    }
    if options.retry {
        let receipt = pending.ok_or("no block publication is waiting to retry")?;
        let response = snapshot
            .request(
                "/api/v1/blocks",
                Method::POST,
                Some(receipt["body"].clone()),
                receipt["key"].as_str(),
                true,
            )
            .await?;
        snapshot.check_current()?;
        super::session::remove(&receipt_path)?;
        println!("{response}");
        return Ok(());
    }
    let bytes =
        match (file, &options.text) {
            (Some(file), None) => package(kind, Path::new(file))?,
            (None, Some(text)) if kind == BlockKind::Gene => text.as_bytes().to_vec(),
            _ => return Err(
                "publish a folder, or one .silicon, .py, .md or .zip file; --text publishes a gene"
                    .into(),
            ),
        };
    blocks::validate_payload(id, &bytes)?;
    let mut body = json!({"id": blocks::canonical_id(id)?});
    if let Some(receipt) = &pending {
        body["id"] = receipt["body"]["id"].clone();
    }
    for (key, value) in [
        ("visibility", &options.visibility),
        ("name", &options.name),
        ("description", &options.description),
    ] {
        if let Some(value) = value {
            body[key] = json!(value);
        }
    }
    if kind == BlockKind::Gene {
        body["text"] = json!(String::from_utf8(bytes)?);
    } else {
        body["archive_base64"] = json!(B64.encode(bytes));
    }
    let receipt = if let Some(receipt) = pending {
        if receipt["api"] != api
            || receipt["context"] != serde_json::to_value(&context)?
            || receipt["body"] != body
        {
            return Err("a block publication is pending in this profile; retry its original ID, file and metadata before another publication".into());
        }
        receipt
    } else {
        json!({"api":api,"context":context,"body":body,"key":uuid::Uuid::new_v4().to_string()})
    };
    super::session::private_write(&receipt_path, &receipt)?;
    let response = snapshot
        .request(
            "/api/v1/blocks",
            Method::POST,
            Some(receipt["body"].clone()),
            receipt["key"].as_str(),
            true,
        )
        .await?;
    snapshot.check_current()?;
    super::session::remove(&receipt_path)?;
    println!("{response}");
    Ok(())
}

/// What gets uploaded: a gene's Markdown, a ZIP as it is, or a package zipped from a folder or
/// from one `.silicon`/`.py` file, which becomes `isi.silicon`, `function.silicon` or `function.py`.
fn package(kind: BlockKind, path: &Path) -> Result<Vec<u8>> {
    let mut files = std::collections::BTreeMap::new();
    if path.is_dir() && kind != BlockKind::Gene {
        add_folder(path, path, &mut files)?;
    } else {
        let extension = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default();
        let root = match (kind, extension) {
            (BlockKind::Isi, "silicon") => "isi.silicon",
            (BlockKind::Function, "silicon") => "function.silicon",
            (BlockKind::Function, "py") => "function.py",
            _ => return Ok(fs::read(path)?),
        };
        files.insert(root.to_owned(), (fs::read(path)?, 0o644));
    }
    Ok(blocks::zip_files(&files)?)
}

fn add_folder(
    root: &Path,
    dir: &Path,
    files: &mut std::collections::BTreeMap<String, (Vec<u8>, u32)>,
) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "file names must be UTF-8")?;
        // Local state, caches and the interpreter's downloaded registry are not part of a package.
        if name.starts_with('.') || name == "__pycache__" {
            continue;
        }
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            add_folder(root, &path, files)?;
        } else if kind.is_file() {
            #[cfg(unix)]
            let mode =
                std::os::unix::fs::PermissionsExt::mode(&entry.metadata()?.permissions()) & 0o777;
            #[cfg(not(unix))]
            let mode = 0o644;
            let relative = path
                .strip_prefix(root)?
                .to_str()
                .ok_or("paths must be UTF-8")?;
            files.insert(relative.replace('\\', "/"), (fs::read(&path)?, mode));
        } else {
            return Err(format!(
                "{} is not a regular file; packages hold only files",
                path.display()
            )
            .into());
        }
    }
    Ok(())
}

pub async fn history(api: &str, id: &str) -> Result<()> {
    blocks::parse_id(id)?;
    super::request(
        api,
        &format!("/api/v1/blocks/{id}/versions"),
        Method::GET,
        None,
    )
    .await
}

pub async fn download(api: &str, spec: &str, destination: Option<&Path>) -> Result<()> {
    let (id, version) = spec
        .split_once('@')
        .map_or((spec, "latest"), |(id, version)| (id, version));
    let (kind, name) = blocks::parse_id(id)?;
    if version != "latest"
        && (!(7..=64).contains(&version.len()) || !version.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(
            "block version must be latest or at least 7 characters of its content hash".into(),
        );
    }
    let target = std::path::absolute(destination.unwrap_or_else(|| Path::new(name)))?;
    if target.exists() && (!target.is_dir() || fs::read_dir(&target)?.next().is_some()) {
        return Err(format!(
            "destination {} is occupied; choose another folder with --dir",
            target.display()
        )
        .into());
    }
    let response = super::request_value(
        api,
        &format!("/api/v1/blocks/{id}/download?version={version}"),
        Method::GET,
        None,
    )
    .await?;
    if blocks::parse_id(response["id"].as_str().unwrap_or_default()) != Ok((kind, name)) {
        return Err("block response returned a different ID".into());
    }
    let bytes = if kind == BlockKind::Gene {
        response["text"]
            .as_str()
            .ok_or("gene response omitted text")?
            .as_bytes()
            .to_vec()
    } else {
        B64.decode(
            response["archive_base64"]
                .as_str()
                .ok_or("block response omitted archive_base64")?,
        )?
    };
    let hash = blocks::content_hash(&bytes);
    if response["version"].as_str() != Some(&hash)
        || (version != "latest" && !hash.starts_with(version))
    {
        return Err("downloaded block does not match its content hash".into());
    }
    blocks::validate_payload(id, &bytes)?;
    let parent = target
        .parent()
        .ok_or("destination has no parent directory")?;
    fs::create_dir_all(parent)?;
    let stage = super::templates::Temporary(parent.join(format!(
        ".starter-block-{}-{}",
        std::process::id(),
        local::unique()
    )));
    fs::create_dir(&stage.0)?;
    if kind == BlockKind::Gene {
        fs::write(stage.0.join(format!("{name}.md")), bytes)?;
    } else {
        blocks::extract_archive(&bytes, &stage.0)?;
    }
    if target.exists() {
        fs::remove_dir(&target)?;
    }
    fs::rename(&stage.0, &target)?;
    println!("downloaded {id}@{hash} in {}", target.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packages_folders_and_single_files() {
        let dir = std::env::temp_dir().join(format!("starter-package-{}", local::unique()));
        fs::create_dir_all(dir.join("researcher/prompts")).unwrap();
        fs::create_dir_all(dir.join("researcher/.registry")).unwrap();
        fs::write(
            dir.join("researcher/isi.silicon"),
            "isi researcher(topic):\n    model = fast\n",
        )
        .unwrap();
        fs::write(dir.join("researcher/prompts/r.md"), "Research.").unwrap();
        fs::write(dir.join("researcher/.DS_Store"), "").unwrap();
        fs::write(dir.join("researcher/.registry/x"), "").unwrap();
        let folder = package(BlockKind::Isi, &dir.join("researcher")).unwrap();
        let names: Vec<_> = blocks::archive_files(&folder)
            .unwrap()
            .into_keys()
            .collect();
        assert_eq!(names, ["isi.silicon", "prompts/r.md"]);
        assert_eq!(
            folder,
            package(BlockKind::Isi, &dir.join("researcher")).unwrap()
        );
        blocks::validate_payload("i:researcher", &folder).unwrap();

        fs::write(dir.join("sentiment.py"), "def score(text):\n    return 0\n").unwrap();
        let single = package(BlockKind::Function, &dir.join("sentiment.py")).unwrap();
        assert!(
            blocks::archive_files(&single)
                .unwrap()
                .contains_key("function.py")
        );
        blocks::validate_payload("f:sentiment", &single).unwrap();
        fs::write(dir.join("gene.md"), "# Careful").unwrap();
        assert_eq!(
            package(BlockKind::Gene, &dir.join("gene.md")).unwrap(),
            b"# Careful"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn routes_canonical_and_legacy_blocks_with_optional_version() {
        for id in [
            "g:creativity",
            "i:researcher@3f2a91c",
            "f:docker",
            "g.creativity",
            "i.researcher@latest",
            "f.docker",
            "gene:creativity",
            "isi:researcher",
            "function:docker",
        ] {
            assert!(is_block(id), "{id}");
        }
        for id in ["s:udd", "s.udd", "tos.classic", "latest"] {
            assert!(!is_block(id), "{id}");
        }
    }
}
