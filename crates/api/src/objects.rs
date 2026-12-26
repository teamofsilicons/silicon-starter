//! The files bucket. A name is the SHA-256 of the bytes, so a file never changes, two copies of the
//! server cannot disagree about it, and saving it twice is harmless. Nothing here deletes a file.
use aws_sdk_s3::{Client, primitives::ByteStream, types::ChecksumAlgorithm};
use sha2::{Digest, Sha256};

pub const BUCKET_SETTING: &str = "STARTER_FILES_BUCKET";
/// Set to "true" for a test bucket on this computer; AWS itself does not need it.
pub const PATH_STYLE_SETTING: &str = "STARTER_FILES_PATH_STYLE";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The Git bundle of a starter.
    Bundle,
    /// The content of one block version.
    Block,
    /// Bytes on their way to Briefcase, sealed like the record that names them.
    Publication,
}
impl Kind {
    fn folder(self) -> &'static str {
        match self {
            Self::Bundle => "bundles",
            Self::Block => "blocks",
            Self::Publication => "publications",
        }
    }
}
/// What a record keeps about its file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stored {
    pub sha256: String,
    pub size: i64,
}
impl Stored {
    pub fn of(bytes: &[u8]) -> Self {
        Self {
            sha256: hex::encode(Sha256::digest(bytes)),
            size: bytes.len() as i64,
        }
    }
}

#[derive(Clone)]
pub struct Objects(Place);
#[derive(Clone)]
enum Place {
    Bucket {
        client: Client,
        bucket: String,
    },
    #[cfg(test)]
    Memory(std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, Vec<u8>>>>),
}
impl Objects {
    /// Access comes from the AWS SDK's normal chain: in a pod its own role, never a key of ours.
    pub async fn from_env() -> Result<Self, String> {
        let bucket = std::env::var(BUCKET_SETTING)
            .ok()
            .filter(|name| !name.trim().is_empty())
            .ok_or_else(|| format!("Set {BUCKET_SETTING} to the bucket for starter files"))?;
        let shared = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
        let config = aws_sdk_s3::config::Builder::from(&shared)
            .force_path_style(std::env::var(PATH_STYLE_SETTING).is_ok_and(|v| v == "true"))
            .build();
        Ok(Self(Place::Bucket {
            client: Client::from_conf(config),
            bucket,
        }))
    }
    #[cfg(test)]
    pub fn memory() -> Self {
        Self(Place::Memory(Default::default()))
    }
    /// Puts other bytes under the name of a saved file, to show that somebody notices.
    #[cfg(test)]
    pub fn damage(&self, kind: Kind, sha256: &str, bytes: Vec<u8>) {
        if let Place::Memory(files) = &self.0 {
            files
                .lock()
                .unwrap()
                .insert(Self::name(kind, sha256), bytes);
        }
    }
    fn name(kind: Kind, sha256: &str) -> String {
        format!("{}/{sha256}", kind.folder())
    }
    /// Save the file before the record that names it, never after.
    pub async fn put(&self, kind: Kind, bytes: Vec<u8>) -> Result<Stored, String> {
        let stored = Stored::of(&bytes);
        let name = Self::name(kind, &stored.sha256);
        match &self.0 {
            Place::Bucket { client, bucket } => {
                client
                    .put_object()
                    .bucket(bucket)
                    .key(name)
                    .content_type("application/octet-stream")
                    .checksum_algorithm(ChecksumAlgorithm::Sha256)
                    .body(ByteStream::from(bytes))
                    .send()
                    .await
                    .map_err(|_| "The file could not be saved")?;
            }
            #[cfg(test)]
            Place::Memory(files) => {
                files.lock().unwrap().insert(name, bytes);
            }
        }
        Ok(stored)
    }
    /// The bytes, only if they are exactly the ones the record names.
    pub async fn get(&self, kind: Kind, stored: &Stored) -> Result<Vec<u8>, String> {
        let name = Self::name(kind, &stored.sha256);
        let bytes = match &self.0 {
            Place::Bucket { client, bucket } => client
                .get_object()
                .bucket(bucket)
                .key(name)
                .send()
                .await
                .map_err(|_| "The file could not be read")?
                .body
                .collect()
                .await
                .map_err(|_| "Reading the file was interrupted")?
                .to_vec(),
            #[cfg(test)]
            Place::Memory(files) => files
                .lock()
                .unwrap()
                .get(&name)
                .cloned()
                .ok_or("The file could not be read")?,
        };
        if Stored::of(&bytes) != *stored {
            return Err("The saved file is not the one its record names".into());
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_file_comes_back_unchanged_or_not_at_all() {
        let objects = Objects::memory();
        for bytes in [vec![], b"\0\xff bundle".to_vec(), vec![1; 9 * 1024 * 1024]] {
            let stored = objects.put(Kind::Bundle, bytes.clone()).await.unwrap();
            assert_eq!(
                stored,
                objects.put(Kind::Bundle, bytes.clone()).await.unwrap()
            );
            assert_eq!(objects.get(Kind::Bundle, &stored).await.unwrap(), bytes);
            assert!(objects.get(Kind::Block, &stored).await.is_err());
            let wrong = Stored {
                size: stored.size + 1,
                ..stored
            };
            assert!(objects.get(Kind::Bundle, &wrong).await.is_err());
        }
    }
}
