//! Durable account-bound publication through Briefcase 4 and Silicon Accounts.
//! A capability transfers private bytes; only a separately authorized commit
//! and explicit public-link operation make the registry release publishable.
use crate::{
    AppState, PublishRequest,
    auth::SessionTokens,
    authority::{Destination, Error, Feature, Result, digest, encode},
    catalog,
    durable::{BYTES, Lease},
    objects::Kind,
};
use axum::http::StatusCode;
use reqwest::{Client, Response};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use silicon_starter_core::{Version, release_version};
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize)]
struct Publication {
    id: Uuid,
    context_id: String,
    starter: String,
    input_hash: String,
    version: Version,
    bundle_hash: String,
    destination: Option<Destination>,
    parent_path: String,
    next_folder: usize,
    upload_id: Option<Uuid>,
    entry_id: Option<Uuid>,
    linked: bool,
    cancelled: bool,
}
impl Publication {
    async fn retained(
        lease: &Lease,
        context: &str,
        candidates: Vec<(String, String, String)>,
    ) -> Result<Option<(String, Self)>> {
        let mut existing = None;
        for (identity, key, input_hash) in candidates {
            if let Some(row) = lease.get::<Self>("publication", &key).await? {
                if row.context_id != context
                    || row.starter != identity
                    || row.input_hash != input_hash
                {
                    return Err(Error::conflict(
                        "Retry the original publication content in its original account",
                    ));
                }
                if existing.is_some() {
                    return Err(Error::conflict(
                        "Multiple publication receipts occupy this action",
                    ));
                }
                existing = Some((key, row));
            }
        }
        Ok(existing)
    }

    fn upload_operation(&self) -> Uuid {
        operation(&json!([self.id, "upload"]))
    }
    fn link_operation(&self) -> Uuid {
        operation(&json!([self.id, "public-link"]))
    }
    async fn save(&self, feature: &Feature, key: &str) -> Result<()> {
        feature
            .lease
            .put("publication", key, self)
            .await
            .map_err(Into::into)
    }
}
fn operation(value: &Value) -> Uuid {
    let hash = sha2::Sha256::digest(value.to_string().as_bytes());
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&hash[..16]);
    bytes[6] = (bytes[6] & 15) | 0x50;
    bytes[8] = (bytes[8] & 63) | 0x80;
    Uuid::from_bytes(bytes)
}
use sha2::Digest;

pub(crate) async fn publish(
    s: &AppState,
    session: &SessionTokens,
    id: &str,
    input: &PublishRequest,
    key: &str,
) -> Result<Version> {
    let provider = Provider::from_env(&s.http)?;
    let feature = crate::feature_routes::feature(s, session).await?;
    let published = publish_with_feature(s, &feature, id, input, key, &provider).await;
    feature.release().await;
    published
}
async fn publish_with_feature(
    s: &AppState,
    feature: &Feature,
    id: &str,
    input: &PublishRequest,
    key: &str,
    provider: &Provider,
) -> Result<Version> {
    let mut identities = vec![id.to_owned()];
    identities.extend(catalog::aliases(&s.db, id).await?);
    let mut stored_key = digest(&encode(&(feature.context_id.as_str(), id, key))?);
    let input_hash = digest(&encode(input)?);
    let mut candidates = Vec::new();
    for identity in identities {
        let candidate_key = digest(&encode(&(feature.context_id.as_str(), &identity, key))?);
        candidates.push((identity, candidate_key, input_hash.clone()));
    }
    let mut row = if let Some((key, row)) =
        Publication::retained(&feature.lease, &feature.context_id, candidates).await?
    {
        stored_key = key;
        row
    } else {
        let version = release_version(&input.version).map_err(|_| {
            Error::new(
                StatusCode::BAD_REQUEST,
                "invalid_version",
                "Choose a valid release version",
            )
        })?;
        if catalog::superseded(&catalog::versions(&s.db, id).await?, version) {
            return Err(Error::conflict(
                "This release version is already published or superseded",
            ));
        }
        let pushed = catalog::bundle(&s.db, id).await?;
        let file = pushed.file.ok_or_else(|| {
            Error::new(
                StatusCode::BAD_REQUEST,
                "bundle_required",
                "Push the committed starter bundle before publishing",
            )
        })?;
        let commit = pushed.commit.ok_or_else(|| {
            Error::new(
                StatusCode::BAD_REQUEST,
                "commit_required",
                "Push the committed starter bundle before publishing",
            )
        })?;
        let selected = input.commit.as_deref().unwrap_or(&input.selector);
        if selected != "latest" && selected != commit {
            return Err(Error::conflict(
                "The selected commit is not the pushed bundle; push that commit before publishing",
            ));
        }
        let bundle = s.objects.get(Kind::Bundle, &file).await?;
        let row = Publication {
            id: Uuid::new_v4(),
            context_id: feature.context_id.clone(),
            starter: id.into(),
            input_hash,
            version: Version {
                version: input.version.clone(),
                commit,
                notes: input.notes.clone(),
                published_at: chrono::Utc::now(),
            },
            bundle_hash: digest(&bundle),
            destination: None,
            parent_path: String::new(),
            next_folder: 0,
            upload_id: None,
            entry_id: None,
            linked: false,
            cancelled: false,
        };
        feature
            .lease
            .put_many(vec![
                ("publication".into(), stored_key.clone(), encode(&row)?),
                (BYTES.into(), row.id.to_string(), bundle),
            ])
            .await?;
        row
    };
    let folders = [
        "starters".to_owned(),
        feature.account_uuid.clone(),
        row.starter.clone(),
        row.version.version.clone(),
    ];
    drive_upload(
        feature,
        &mut row,
        &stored_key,
        provider,
        &folders,
        "starter.git.bundle",
        true,
    )
    .await?;
    // Record the release only after both provider commit and explicit public
    // access are confirmed. The durable receipt can restore a lost local save.
    let mut tx = s.db.begin().await.map_err(catalog::Failed::from)?;
    feature.lease.held(&mut tx).await?;
    if !catalog::record_release(&mut tx, id, &row.version, row.entry_id).await? {
        return Err(Error::conflict("Another release occupies this version"));
    }
    tx.commit().await.map_err(catalog::Failed::from)?;
    Ok(row.version)
}

/// Opens the account's place for one block publication. None in the explicitly
/// unconfigured local registry mode, which has no Briefcase.
pub(crate) async fn block_feature(
    s: &AppState,
    session: &SessionTokens,
) -> Result<Option<Feature>> {
    if provider_unconfigured() {
        return Ok(None);
    }
    crate::feature_routes::feature(s, session).await.map(Some)
}
/// One action key stands for one content, also when it is sent again.
pub(crate) async fn retain_block_intent(
    feature: &Feature,
    key: &str,
    input: &impl Serialize,
) -> Result<()> {
    let hash = digest(&encode(input)?);
    if feature
        .lease
        .get::<String>("block-action", key)
        .await?
        .is_some_and(|saved| saved != hash)
    {
        return Err(Error::conflict(
            "Retry the original block action unchanged or start a new action",
        ));
    }
    feature.lease.put("block-action", key, &hash).await?;
    Ok(())
}
fn provider_unconfigured() -> bool {
    std::env::var_os("STARTER_ACCOUNTS_APP_SECRET").is_none()
        && std::env::var_os("ACCOUNTS_APP_SECRET").is_none()
}
pub(crate) async fn publish_block(
    s: &AppState,
    feature: &Feature,
    block: &silicon_starter_core::blocks::Block,
    bytes: &[u8],
    key: &str,
) -> Result<Uuid> {
    let provider = Provider::from_env(&s.http)?;
    publish_block_with_feature(feature, block, bytes, key, &provider).await
}
async fn publish_block_with_feature(
    feature: &Feature,
    block: &silicon_starter_core::blocks::Block,
    bytes: &[u8],
    key: &str,
    provider: &Provider,
) -> Result<Uuid> {
    if block.owner_uuid != feature.account_uuid || digest(bytes) != block.version {
        return Err(Error::conflict(
            "Block content or account does not match the selected action",
        ));
    }
    let (kind, slug) = silicon_starter_core::blocks::parse_id(&block.id)
        .map_err(|_| Error::conflict("Invalid block identity"))?;
    let legacy_kind = match kind {
        silicon_starter_core::blocks::BlockKind::Gene => "gene",
        silicon_starter_core::blocks::BlockKind::Isi => "isi",
        silicon_starter_core::blocks::BlockKind::Function => "function",
    };
    let input_hash_for = |id: &str| {
        digest(
            &json!([
                id,
                block.owner,
                if block.name == block.id {
                    id
                } else {
                    &block.name
                },
                block.description,
                block.visibility,
                block.version
            ])
            .to_string()
            .into_bytes(),
        )
    };
    let input_hash = input_hash_for(&block.id);
    let mut stored_key = digest(&encode(&("block-v2", &feature.context_id, &block.id, key))?);
    let mut candidates = Vec::new();
    for identity in [block.id.clone(), format!("{legacy_kind}:{slug}")] {
        let candidate_key = digest(&encode(&("block-v2", &feature.context_id, &identity, key))?);
        let candidate_hash = input_hash_for(&identity);
        candidates.push((identity, candidate_key, candidate_hash));
    }
    let mut row = if let Some((key, row)) =
        Publication::retained(&feature.lease, &feature.context_id, candidates).await?
    {
        stored_key = key;
        row
    } else {
        let row = Publication {
            id: Uuid::new_v4(),
            context_id: feature.context_id.clone(),
            starter: block.id.clone(),
            input_hash,
            version: Version {
                version: block.version.clone(),
                commit: block.version.clone(),
                notes: String::new(),
                published_at: block.updated_at,
            },
            bundle_hash: digest(bytes),
            destination: None,
            parent_path: String::new(),
            next_folder: 0,
            upload_id: None,
            entry_id: None,
            linked: false,
            cancelled: false,
        };
        feature
            .lease
            .put_many(vec![
                ("publication".into(), stored_key.clone(), encode(&row)?),
                (BYTES.into(), row.id.to_string(), bytes.to_vec()),
            ])
            .await?;
        row
    };
    let folders = [
        "blocks".to_owned(),
        feature.account_uuid.clone(),
        legacy_kind.into(),
        slug.into(),
        block.version.clone(),
    ];
    let filename = if kind == silicon_starter_core::blocks::BlockKind::Gene {
        "gene.md"
    } else {
        "block.zip"
    };
    let public = matches!(block.visibility, silicon_starter_core::Visibility::Public);
    drive_upload(
        feature,
        &mut row,
        &stored_key,
        provider,
        &folders,
        filename,
        public,
    )
    .await?;

    row.entry_id
        .ok_or_else(|| Error::unavailable("Briefcase omitted the completed block entry"))
}
async fn drive_upload(
    feature: &Feature,
    row: &mut Publication,
    stored_key: &str,
    provider: &Provider,
    folders: &[String],
    filename: &str,
    public: bool,
) -> Result<()> {
    if row.cancelled {
        return Err(Error::conflict(
            "This publication was cancelled; create a new action",
        ));
    }
    if !row.linked {
        provider.check_contract().await?;
        // Bind the selected account before the first provider mutation. Later
        // endpoint roots, refreshes and newly granted families must match it.
        let selected = feature.destination();
        if row.destination.as_ref().is_some_and(|d| d != &selected) {
            return Err(Error::conflict(
                "This publication belongs to its original Briefcase destination; restore that permission",
            ));
        }
        if row.destination.is_none() {
            row.destination = Some(selected);
            row.save(feature, stored_key).await?;
        }
        while row.next_folder < folders.len() {
            let name = &folders[row.next_folder];
            let op = operation(&json!([
                "starter-folders-v1",
                feature.accounts.app_id,
                row.destination,
                row.parent_path,
                name
            ]));
            let value = provider
                .json(
                    feature,
                    row,
                    "briefcase.folders.create",
                    "/api/v1/obo/folders/create",
                    &json!({"operation_id":op,"parent_path":row.parent_path,"name":name}),
                )
                .await?;
            row.parent_path = value["path"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| Error::unavailable("Briefcase omitted the created folder path"))?
                .to_owned();
            row.next_folder += 1;
            row.save(feature, stored_key).await?;
        }
        let operation_id = row.upload_operation();
        // Always reconcile before resending any bytes, including after a
        // response loss or backend restart. The operation UUID never changes.
        let status = provider
            .json(
                feature,
                row,
                "briefcase.uploads.status",
                "/api/v1/obo/uploads/status",
                &json!({"operation_id":operation_id}),
            )
            .await;
        let mut current = match status {
            Ok(v) => Some(v),
            Err(e) if e.status == StatusCode::NOT_FOUND => None,
            Err(e) => return Err(e),
        };
        if let Some(status) = &current {
            validate_status(status, operation_id, row.upload_id)?;
        }
        if current.as_ref().is_none_or(|v| v["state"] == "reserved") {
            let bytes = feature
                .lease
                .get_bytes(BYTES, &row.id.to_string())
                .await?
                .ok_or_else(|| {
                    Error::unavailable("The original publication bytes are unavailable")
                })?;
            if digest(&bytes) != row.bundle_hash {
                return Err(Error::conflict("The saved publication content changed"));
            }
            let reservation=provider.json(feature,row,"briefcase.uploads.reserve","/api/v1/obo/uploads/reserve",&json!({"operation_id":operation_id,"parent_path":row.parent_path,"name":filename,"content_type":"application/octet-stream","size":bytes.len(),"sha256":row.bundle_hash})).await?;
            let upload_id = validate_status(&reservation, operation_id, row.upload_id)?;
            row.upload_id = Some(upload_id);
            row.save(feature, stored_key).await?;
            if reservation["state"] == "reserved" {
                let capability = reservation["capability"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        Error::unavailable("Upload reservation is awaiting a fresh capability")
                    })?;
                let transferred = provider.transfer(upload_id, capability, bytes).await?;
                validate_status(&transferred, operation_id, Some(upload_id))?;
                current = Some(transferred);
            } else {
                current = Some(reservation);
            }
        }
        let mut status =
            current.ok_or_else(|| Error::unavailable("Briefcase upload state is unavailable"))?;
        let upload_id = validate_status(&status, operation_id, row.upload_id)?;
        row.upload_id = Some(upload_id);
        row.save(feature, stored_key).await?;
        if status["state"] == "staged" {
            status = provider
                .json(
                    feature,
                    row,
                    "briefcase.uploads.commit",
                    "/api/v1/obo/uploads/commit",
                    &json!({"operation_id":operation_id,"upload_id":upload_id}),
                )
                .await?;
            validate_status(&status, operation_id, Some(upload_id))?;
        }
        if status["state"] != "committed" {
            if matches!(status["state"].as_str(), Some("cancelled" | "expired")) {
                return Err(Error::conflict(
                    "The original Briefcase upload expired or was cancelled; start a new publication",
                ));
            }
            return Err(Error::unavailable(
                "Briefcase is reconciling the original upload; retry the same publication",
            ));
        }
        let entry = uuid(&status["published_entry_id"])?;
        if row.entry_id.is_some_and(|previous| previous != entry) {
            return Err(Error::conflict(
                "Briefcase returned a different published entry",
            ));
        }
        row.entry_id = Some(entry);
        row.save(feature, stored_key).await?;
        if public {
            let link = provider
                .json(
                    feature,
                    row,
                    "briefcase.link_access.update",
                    "/api/v1/obo/link-access",
                    &json!({"operation_id":row.link_operation(),"entry_id":entry,"enabled":true}),
                )
                .await?;
            if link["enabled"] != true || link["effective"] != true {
                return Err(Error::unavailable(
                    "Briefcase did not confirm public-link access",
                ));
            }
        }
        row.linked = true;
        row.save(feature, stored_key).await?;
    }
    Ok(())
}
fn uuid(value: &Value) -> Result<Uuid> {
    value
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
        .filter(|id| !id.is_nil())
        .ok_or_else(|| Error::unavailable("Briefcase returned an invalid upload identity"))
}
fn validate_status(value: &Value, operation: Uuid, expected: Option<Uuid>) -> Result<Uuid> {
    if uuid(&value["operation_id"])? != operation {
        return Err(Error::conflict(
            "Briefcase returned a different logical upload",
        ));
    }
    let id = uuid(&value["upload_id"])?;
    if expected.is_some_and(|e| e != id) {
        return Err(Error::conflict(
            "Briefcase returned a different upload reservation",
        ));
    }
    Ok(id)
}
/// Contract 4 brought the Silicon Accounts receiver. From there on the number of the whole contract
/// says nothing about Starter's calls: Briefcase gives an operation a new revision whenever a caller
/// could notice a change in it, so each operation that Starter calls is matched exactly.
fn verify_contract(value: &Value) -> Result<()> {
    let number = |part: &str| {
        part.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| part.parse::<u32>().ok())
            .flatten()
    };
    let since_4 = value["contract_version"].as_str().is_some_and(|v| {
        let parts: Option<Vec<_>> = v.split('.').map(number).collect();
        parts.is_some_and(|parts| parts.len() == 3 && parts[0] >= 4)
    });
    if value["service"] != "silicon-briefcase" || value["selected_api_version"] != "v1" || !since_4
    {
        return Err(Error::unavailable(
            "Briefcase requires the Silicon Accounts receiver rollout",
        ));
    }
    let operations = value["operations"]
        .as_array()
        .ok_or_else(|| Error::unavailable("Briefcase omitted its operation contract"))?;
    for (method, path, revision) in [
        ("POST", "/obo/folders/create", "3.0.0"),
        ("POST", "/obo/uploads/reserve", "3.0.0"),
        ("POST", "/obo/uploads/status", "3.0.0"),
        ("POST", "/obo/uploads/commit", "3.0.0"),
        ("POST", "/obo/link-access", "3.0.0"),
        ("PUT", "/obo/uploads/{upload_id}/content", "2.1.0"),
    ] {
        if !operations
            .iter()
            .any(|op| op["path"] == path && op["method"] == method && op["version"] == revision)
        {
            return Err(Error::unavailable(
                "Briefcase has not activated delegated publication operations",
            ));
        }
    }
    Ok(())
}

const TIME_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);
struct Provider {
    http: Client,
    base: String,
}
impl Provider {
    fn from_env(http: &Client) -> Result<Self> {
        Self::new(&crate::endpoints::briefcase_backend()?, http)
    }
    fn new(base: &str, http: &Client) -> Result<Self> {
        crate::endpoints::validate_url(base)?;
        Ok(Self {
            http: http.clone(),
            base: base.trim_end_matches('/').into(),
        })
    }
    async fn check_contract(&self) -> Result<()> {
        let response = self
            .http
            .get(format!("{}/api/version", self.base))
            .timeout(TIME_LIMIT)
            .send()
            .await
            .map_err(|_| Error::unavailable("Briefcase version check failed"))?;
        verify_contract(&read_json(response).await?)
    }
    async fn json(
        &self,
        feature: &Feature,
        row: &Publication,
        endpoint: &str,
        path: &str,
        body: &Value,
    ) -> Result<Value> {
        if row.destination.as_ref() != Some(&feature.destination()) {
            return Err(Error::conflict(
                "This publication belongs to a different Briefcase account",
            ));
        }
        // Briefcase consumes proofs: every request, including reconciliation,
        // gets a fresh proof while the durable operation manifest stays fixed.
        let proof = feature.proof(endpoint).await?;
        let response = self
            .http
            .post(format!("{}{path}", self.base))
            .timeout(TIME_LIMIT)
            .header("authorization", format!("Proof {proof}"))
            .json(body)
            .send()
            .await
            .map_err(|_| {
                Error::unavailable(
                    "Briefcase response is uncertain; retry the original publication",
                )
            })?;
        read_json(response).await
    }
    async fn transfer(&self, id: Uuid, capability: &str, bytes: Vec<u8>) -> Result<Value> {
        // The upload capability alone transfers bytes into the bound reservation.
        let request = self
            .http
            .put(format!("{}/api/v1/obo/uploads/{id}/content", self.base))
            .timeout(TIME_LIMIT)
            .header("x-briefcase-upload-capability", capability)
            .header("content-type", "application/octet-stream")
            .body(bytes);
        read_json(request.send().await.map_err(|_|Error::unavailable("Upload transfer response is uncertain; retry the original publication to check its status"))?).await
    }
}
async fn read_json(mut response: Response) -> Result<Value> {
    let status = response.status();
    if !status.is_success() {
        return Err(match status.as_u16() {
            404 => Error::new(
                StatusCode::NOT_FOUND,
                "provider_not_found",
                "Briefcase has no matching resource",
            ),
            403 => Error::new(
                StatusCode::FORBIDDEN,
                "briefcase_forbidden",
                "The approved Briefcase account cannot perform this action",
            ),
            409 => Error::conflict("Briefcase reports a conflict with this original operation"),
            412 => {
                let mut e = Error::permission();
                e.status = StatusCode::PRECONDITION_FAILED;
                e
            }
            _ => Error::unavailable(
                "Briefcase could not finish this operation; retain its original identity for retry",
            ),
        });
    }
    let mut body = vec![];
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| Error::unavailable("Briefcase response was interrupted"))?
    {
        if body.len() + chunk.len() > 128 * 1024 {
            return Err(Error::unavailable("Briefcase response exceeded its bound"));
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body)
        .map_err(|_| Error::unavailable("Briefcase returned an unreadable response"))
}

#[cfg(test)]
mod contract_tests {
    use super::*;

    // The publication operations as Briefcase 4.1.0 to 5.5.0 serve them, plus the
    // retired telemetry relay it still lists for 4.0 clients.
    fn served(contract: &str) -> Value {
        json!({
            "service": "silicon-briefcase",
            "selected_api_version": "v1",
            "supported_api_versions": ["v1"],
            "contract_version": contract,
            "build": contract,
            "operations": [
                {"id":"reserveDelegatedUpload","version":"3.0.0","method":"POST","path":"/obo/uploads/reserve"},
                {"id":"commitDelegatedUpload","version":"3.0.0","method":"POST","path":"/obo/uploads/commit"},
                {"id":"getDelegatedUploadStatus","version":"3.0.0","method":"POST","path":"/obo/uploads/status"},
                {"id":"transferDelegatedUpload","version":"2.1.0","method":"PUT","path":"/obo/uploads/{upload_id}/content"},
                {"id":"submitTelemetry","version":"1.0.0","method":"POST","path":"/telemetry"},
                {"id":"createFolderOnBehalfOfMember","version":"3.0.0","method":"POST","path":"/obo/folders/create"},
                {"id":"listEntriesOnBehalfOfMember","version":"3.1.0","method":"POST","path":"/obo/entries/list"},
                {"id":"setLinkAccessOnBehalfOfMember","version":"3.0.0","method":"POST","path":"/obo/link-access"},
            ],
        })
    }
    fn refusal(value: &Value) -> String {
        verify_contract(value).unwrap_err().value()["error"]["message"]
            .as_str()
            .unwrap()
            .into()
    }

    #[test]
    fn every_contract_since_4_is_accepted() {
        for contract in ["4.0.0", "4.1.0", "4.12.3", "5.0.0", "5.5.0", "40.0.0"] {
            assert!(verify_contract(&served(contract)).is_ok(), "{contract}");
        }
    }

    #[test]
    fn older_and_malformed_contracts_are_refused() {
        for contract in [
            "3.0.0",
            "3.9.9",
            "5",
            "4.1",
            "4.1.0.0",
            "4..0",
            "+5.5.0",
            "4.1.0-rc.1",
        ] {
            assert_eq!(
                refusal(&served(contract)),
                "Briefcase requires the Silicon Accounts receiver rollout",
                "{contract}"
            );
        }
        let mut numeric = served("4.1.0");
        numeric["contract_version"] = json!(4.1);
        assert!(verify_contract(&numeric).is_err());
        let mut other = served("4.1.0");
        other["selected_api_version"] = json!("v2");
        assert!(verify_contract(&other).is_err());
        other = served("4.1.0");
        other["service"] = json!("silicon-drive");
        assert!(verify_contract(&other).is_err());
    }

    #[test]
    fn a_later_release_must_keep_every_publication_operation() {
        let mut changed = served("5.5.0");
        changed["operations"][1]["version"] = json!("3.1.0");
        assert_eq!(
            refusal(&changed),
            "Briefcase has not activated delegated publication operations"
        );
        let mut missing = served("4.1.0");
        missing["operations"].as_array_mut().unwrap().remove(7);
        assert!(verify_contract(&missing).is_err());
        let mut omitted = served("4.1.0");
        omitted.as_object_mut().unwrap().remove("operations");
        assert_eq!(
            refusal(&omitted),
            "Briefcase omitted its operation contract"
        );
    }
}

#[cfg(test)]
mod namespace_tests {
    use super::*;

    #[tokio::test]
    async fn legacy_receipts_retain_operation_and_validate_context_and_input() {
        let state = crate::testing::state().await;
        let lease = state.publications.lease("account").await.unwrap();
        let original = Publication {
            id: Uuid::new_v4(),
            context_id: "context".into(),
            starter: "alice.udd".into(),
            input_hash: "unchanged".into(),
            version: Version {
                version: "1.0".into(),
                commit: "a".repeat(40),
                notes: String::new(),
                published_at: chrono::Utc::now(),
            },
            bundle_hash: "bundle".into(),
            destination: None,
            parent_path: "original/path".into(),
            next_folder: 2,
            upload_id: Some(Uuid::new_v4()),
            entry_id: None,
            linked: false,
            cancelled: false,
        };
        lease
            .put("publication", "legacy-key", &original)
            .await
            .unwrap();
        let candidates = vec![
            ("s.udd".into(), "canonical-key".into(), "unchanged".into()),
            ("alice.udd".into(), "legacy-key".into(), "unchanged".into()),
        ];
        let (key, retained) = Publication::retained(&lease, "context", candidates.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(key, "legacy-key");
        assert_eq!(retained.id, original.id);
        assert_eq!(retained.upload_id, original.upload_id);
        assert_eq!(retained.parent_path, original.parent_path);
        assert!(
            Publication::retained(&lease, "other-account-context", candidates.clone())
                .await
                .is_err()
        );
        let mut changed = candidates.clone();
        changed[1].2 = "changed-content".into();
        assert!(
            Publication::retained(&lease, "context", changed)
                .await
                .is_err()
        );
        let mut duplicate = original.clone();
        duplicate.starter = "s.udd".into();
        lease
            .put("publication", "canonical-key", &duplicate)
            .await
            .unwrap();
        assert!(
            Publication::retained(&lease, "context", candidates)
                .await
                .is_err()
        );
    }
}

/// Whole publications against a made-up Accounts and Briefcase.
#[cfg(test)]
mod publication_tests {
    use super::*;
    use crate::{
        accounts::Accounts,
        testing::{ALICE, copies, person},
    };
    use axum::{
        Json, Router,
        body::Bytes,
        extract::{Path, State},
        routing::{get, post, put},
    };
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex},
        time::Duration,
    };

    #[derive(Default)]
    struct Drive {
        /// Per operation: the upload, its state and its bytes.
        uploads: HashMap<String, (Uuid, &'static str, Vec<u8>)>,
        links: usize,
        /// Accepted, but the answer is lost.
        lose_next_commit: bool,
    }
    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<Drive>>);
    impl Fake {
        fn upload(&self, body: &Value) -> Value {
            let operation = body["operation_id"].as_str().unwrap();
            let drive = self.0.lock().unwrap();
            let (id, state, _) = &drive.uploads[operation];
            json!({"operation_id":operation,"upload_id":id,"state":state,"capability":"once","published_entry_id":id})
        }
    }
    async fn start() -> (Fake, String) {
        let fake = Fake::default();
        let operations: Vec<_> = [
            ("POST", "/obo/folders/create", "3.0.0"),
            ("POST", "/obo/uploads/reserve", "3.0.0"),
            ("POST", "/obo/uploads/status", "3.0.0"),
            ("POST", "/obo/uploads/commit", "3.0.0"),
            ("POST", "/obo/link-access", "3.0.0"),
            ("PUT", "/obo/uploads/{upload_id}/content", "2.1.0"),
        ]
        .iter()
        .map(|(method, path, version)| json!({"method":method,"path":path,"version":version}))
        .collect();
        let contract = json!({"service":"silicon-briefcase","selected_api_version":"v1","contract_version":"4.1.0","operations":operations});
        let app = Router::new()
            .route("/api/version", get(move || async move { Json(contract) }))
            .route(
                "/v1/proofs/user-verification",
                post(|Json(body): Json<Value>| async move {
                    Json(json!({"kind":"user_verification","issuing_app":"starter","receiving_app":"briefcase",
                        "user":{"uuid":body["subject_token"]},"scopes":body["scopes"],"proof_token":"sap_test"}))
                }),
            )
            .route(
                "/api/v1/obo/folders/create",
                post(|Json(body): Json<Value>| async move {
                    let path = |name: &str| body[name].as_str().unwrap().to_owned();
                    Json(json!({"path":format!("{}/{}", path("parent_path"), path("name"))}))
                }),
            )
            .route(
                "/api/v1/obo/uploads/status",
                post(|State(fake): State<Fake>, Json(body): Json<Value>| async move {
                    let known = fake
                        .0
                        .lock()
                        .unwrap()
                        .uploads
                        .contains_key(body["operation_id"].as_str().unwrap());
                    if known {
                        Ok(Json(fake.upload(&body)))
                    } else {
                        Err(StatusCode::NOT_FOUND)
                    }
                }),
            )
            .route(
                "/api/v1/obo/uploads/reserve",
                post(|State(fake): State<Fake>, Json(body): Json<Value>| async move {
                    let operation = body["operation_id"].as_str().unwrap().to_owned();
                    fake.0
                        .lock()
                        .unwrap()
                        .uploads
                        .entry(operation)
                        .or_insert((Uuid::new_v4(), "reserved", vec![]));
                    Json(fake.upload(&body))
                }),
            )
            .route(
                "/api/v1/obo/uploads/{id}/content",
                put(|State(fake): State<Fake>, Path(id): Path<Uuid>, bytes: Bytes| async move {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    let operation = {
                        let mut drive = fake.0.lock().unwrap();
                        let (operation, upload) =
                            drive.uploads.iter_mut().find(|(_, u)| u.0 == id).unwrap();
                        assert_eq!(upload.1, "reserved", "bytes were sent twice");
                        upload.1 = "staged";
                        upload.2 = bytes.to_vec();
                        operation.clone()
                    };
                    Json(fake.upload(&json!({"operation_id":operation})))
                }),
            )
            .route(
                "/api/v1/obo/uploads/commit",
                post(|State(fake): State<Fake>, Json(body): Json<Value>| async move {
                    let lost = {
                        let mut drive = fake.0.lock().unwrap();
                        let operation = body["operation_id"].as_str().unwrap();
                        drive.uploads.get_mut(operation).unwrap().1 = "committed";
                        std::mem::take(&mut drive.lose_next_commit)
                    };
                    if lost {
                        Err(StatusCode::BAD_GATEWAY)
                    } else {
                        Ok(Json(fake.upload(&body)))
                    }
                }),
            )
            .route(
                "/api/v1/obo/link-access",
                post(|State(fake): State<Fake>| async move {
                    fake.0.lock().unwrap().links += 1;
                    Json(json!({"enabled":true,"effective":true}))
                }),
            )
            .with_state(fake.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (fake, address)
    }
    async fn publish_at(s: &AppState, address: &str, version: &str, key: &str) -> Result<Version> {
        let feature =
            Feature::open(Accounts::for_test(address), &s.publications, &person(ALICE)).await?;
        let input = PublishRequest {
            selector: "latest".into(),
            version: version.into(),
            commit: None,
            notes: "release".into(),
        };
        let provider = Provider::new(address, &s.http)?;
        let published = publish_with_feature(s, &feature, "s.udd", &input, key, &provider).await;
        feature.release().await;
        published
    }

    #[tokio::test]
    async fn two_copies_publish_a_version_once_and_continue_each_other() {
        let (fake, address) = start().await;
        let (here, there) = copies().await;
        crate::tests::pushed(&here, "s.udd", crate::Visibility::Public, b"the bundle").await;

        // The same action, sent to both copies at the same time.
        let key = "an-action-key-of-the-person";
        let (one, two) = tokio::join!(
            publish_at(&here, &address, "1.0", key),
            publish_at(&there, &address, "1.0", key)
        );
        let (one, two) = (one.unwrap(), two.unwrap());
        assert_eq!(one.published_at, two.published_at);
        // Another action for the same version.
        let late = publish_at(&there, &address, "1.0", "some-other-action-key").await;
        assert_eq!(late.unwrap_err().status, StatusCode::CONFLICT);

        // Briefcase has the second version, but this copy never heard it. The other one continues.
        fake.0.lock().unwrap().lose_next_commit = true;
        let key = "the-key-of-a-second-action";
        let lost = publish_at(&here, &address, "1.1", key).await.unwrap_err();
        assert_eq!(lost.status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            crate::catalog::versions(&there.db, "s.udd")
                .await
                .unwrap()
                .len(),
            1
        );
        publish_at(&there, &address, "1.1", key).await.unwrap();

        let versions = crate::catalog::versions(&here.db, "s.udd").await.unwrap();
        let names: Vec<_> = versions.iter().map(|v| v.version.as_str()).collect();
        assert_eq!(names, ["1.0", "1.1"]);
        {
            let drive = fake.0.lock().unwrap();
            assert_eq!(drive.uploads.len(), 2);
            assert!(drive.uploads.values().all(|u| u.2 == b"the bundle"));
            assert_eq!(drive.links, 2);
        }
        let entries: i64 = sqlx::query_scalar("SELECT count(*) FROM briefcase_entries")
            .fetch_one(&here.db)
            .await
            .unwrap();
        assert_eq!(entries, 1, "both versions name the same commit");
    }

    #[tokio::test]
    async fn a_block_goes_to_briefcase_once() {
        let (fake, address) = start().await;
        let (here, there) = copies().await;
        let bytes = b"# A gene";
        let block = silicon_starter_core::blocks::Block {
            id: "g.docker".into(),
            kind: silicon_starter_core::blocks::BlockKind::Gene,
            name: "Docker".into(),
            description: String::new(),
            owner: "c:alice".into(),
            owner_uuid: ALICE.into(),
            visibility: crate::Visibility::Private,
            version: digest(bytes),
            downloads: 0,
            updated_at: chrono::Utc::now(),
        };
        let mut entries = Vec::new();
        for s in [&here, &there] {
            let accounts = Accounts::for_test(&address);
            let feature = Feature::open(accounts, &s.publications, &person(ALICE))
                .await
                .unwrap();
            let provider = Provider::new(&address, &s.http).unwrap();
            let key = "an-action-key-of-the-person";
            entries.push(
                publish_block_with_feature(&feature, &block, bytes, key, &provider)
                    .await
                    .unwrap(),
            );
            retain_block_intent(&feature, key, &"content")
                .await
                .unwrap();
            if entries.len() == 2 {
                let other = retain_block_intent(&feature, key, &"other content").await;
                assert_eq!(other.unwrap_err().status, StatusCode::CONFLICT);
            }
            feature.release().await;
        }
        assert_eq!(entries[0], entries[1]);
        let drive = fake.0.lock().unwrap();
        assert_eq!((drive.uploads.len(), drive.links), (1, 0));
    }
}
