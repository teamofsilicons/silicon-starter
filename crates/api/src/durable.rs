//! Sealed progress of publications, so that any copy of the server can continue one after a retry.
//! A lease keeps other requests out of the same place while one works in it: a row, not a held
//! connection. Every read and write checks that the lease is still this request's own.
use crate::{
    catalog::Failed,
    objects::{Kind, Objects, Stored},
    seal::{Sealer, feature_binding},
};
use serde::{Serialize, de::DeserializeOwned};
use sqlx::{PgConnection, PgPool};
use std::time::Duration;
use tokio::{task::JoinHandle, time::Instant};
use uuid::Uuid;

/// Contents of this kind are large and go to the files bucket.
pub(crate) const BYTES: &str = "publication-bytes";
const BUSY: &str = "Another feature operation is running; retry the same request";
const LOST: &str = "Feature lease expired; retry the same operation";

/// The reason goes to the log, `message` to the person.
fn failed(message: &'static str) -> impl Fn(sqlx::Error) -> String {
    move |error| {
        let _ = Failed::from(error);
        message.into()
    }
}

#[derive(Clone)]
pub(crate) struct FeatureStore {
    db: PgPool,
    objects: Objects,
    sealer: Sealer,
    /// How long a lease outlives a copy that stopped without giving it back.
    pub(crate) lease_time: Duration,
    /// How long a request waits for one that works in the same place.
    pub(crate) patience: Duration,
}
impl FeatureStore {
    pub(crate) fn new(db: PgPool, objects: Objects, sealer: Sealer) -> Self {
        Self {
            db,
            objects,
            sealer,
            lease_time: Duration::from_secs(120),
            patience: Duration::from_secs(20),
        }
    }
    /// Waits for its turn without holding a connection.
    pub(crate) async fn lease(&self, namespace: &str) -> Result<Lease, String> {
        let give_up = Instant::now() + self.patience;
        // It exists before the row does: a request that is cut off right here returns it too.
        let mut lease = Lease {
            store: self.clone(),
            namespace: namespace.into(),
            owner: Uuid::new_v4(),
            renewal: None,
            released: false,
        };
        while !self.take(namespace, lease.owner).await? {
            // Slightly random, so that waiting requests do not all ask at the same moment.
            let pause = Duration::from_millis(100 + u64::from(Uuid::new_v4().as_bytes()[0]));
            if Instant::now() + pause > give_up {
                lease.released = true;
                return Err(BUSY.into());
            }
            tokio::time::sleep(pause).await;
        }
        lease.renewal = Some(self.keep(namespace.into(), lease.owner));
        Ok(lease)
    }
    async fn take(&self, namespace: &str, owner: Uuid) -> Result<bool, String> {
        let changed = sqlx::query(
            "INSERT INTO feature_locks (namespace, owner, expires_at)
             VALUES ($1, $2, clock_timestamp() + make_interval(secs => $3))
             ON CONFLICT (namespace) DO UPDATE
             SET owner = excluded.owner, expires_at = excluded.expires_at
             WHERE feature_locks.expires_at < clock_timestamp()",
        )
        .bind(namespace)
        .bind(owner)
        .bind(self.lease_time.as_secs_f64())
        .execute(&self.db)
        .await
        .map_err(failed("Feature lease could not be acquired"))?;
        Ok(changed.rows_affected() == 1)
    }
    /// Renews the lease until it is given back, however slow Accounts or Briefcase are. A lease that
    /// ran out or belongs to somebody else is never taken back.
    fn keep(&self, namespace: String, owner: Uuid) -> JoinHandle<()> {
        let store = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(store.lease_time / 4).await;
                let renewed = sqlx::query(
                    "UPDATE feature_locks SET expires_at = clock_timestamp() + make_interval(secs => $3)
                     WHERE namespace = $1 AND owner = $2 AND expires_at >= clock_timestamp()",
                )
                .bind(&namespace)
                .bind(owner)
                .bind(store.lease_time.as_secs_f64())
                .execute(&store.db)
                .await;
                // When the database does not answer, the next round tries again: there is time for three.
                if renewed.is_ok_and(|done| done.rows_affected() == 0) {
                    break;
                }
            }
        })
    }
    async fn give_back(&self, namespace: &str, owner: Uuid) {
        // If this fails, the lease runs out by itself.
        let _ = sqlx::query("DELETE FROM feature_locks WHERE namespace = $1 AND owner = $2")
            .bind(namespace)
            .bind(owner)
            .execute(&self.db)
            .await;
    }
}

pub(crate) struct Lease {
    store: FeatureStore,
    namespace: String,
    owner: Uuid,
    renewal: Option<JoinHandle<()>>,
    released: bool,
}
impl Lease {
    /// Checks the lease inside a transaction and holds it until that ends, so nobody else can take
    /// it between the check and the change.
    pub(crate) async fn held(&self, db: &mut PgConnection) -> Result<(), String> {
        let held: Option<i32> = sqlx::query_scalar(
            "SELECT 1 FROM feature_locks
             WHERE namespace = $1 AND owner = $2 AND expires_at >= clock_timestamp() FOR UPDATE",
        )
        .bind(&self.namespace)
        .bind(self.owner)
        .fetch_optional(db)
        .await
        .map_err(failed("Could not verify feature lease"))?;
        held.map(|_| ()).ok_or_else(|| LOST.into())
    }
    pub(crate) async fn get_bytes(&self, kind: &str, id: &str) -> Result<Option<Vec<u8>>, String> {
        type Row = (Option<Vec<u8>>, Option<String>, Option<i64>);
        let row: Option<Row> = sqlx::query_as(
            "SELECT i.value, i.sha256, i.size FROM feature_locks l
             LEFT JOIN feature_items i ON i.namespace = l.namespace AND i.kind = $3 AND i.id = $4
             WHERE l.namespace = $1 AND l.owner = $2 AND l.expires_at >= clock_timestamp()",
        )
        .bind(&self.namespace)
        .bind(self.owner)
        .bind(kind)
        .bind(id)
        .fetch_optional(&self.store.db)
        .await
        .map_err(failed("Could not read feature state"))?;
        let sealed = match row.ok_or(LOST)? {
            (Some(value), _, _) => value,
            (None, Some(sha256), Some(size)) => {
                let stored = Stored { sha256, size };
                self.store.objects.get(Kind::Publication, &stored).await?
            }
            _ => return Ok(None),
        };
        self.store
            .sealer
            .open(&feature_binding(&self.namespace, kind, id), &sealed)
            .map(Some)
            .map_err(|_| "Feature state does not match its encryption key or context".into())
    }
    pub(crate) async fn get<T: DeserializeOwned>(
        &self,
        kind: &str,
        id: &str,
    ) -> Result<Option<T>, String> {
        self.get_bytes(kind, id)
            .await?
            .map(|v| {
                serde_json::from_slice(&v).map_err(|_| "Saved feature state is invalid".into())
            })
            .transpose()
    }
    pub(crate) async fn put<T: Serialize>(
        &self,
        kind: &str,
        id: &str,
        value: &T,
    ) -> Result<(), String> {
        self.put_many(vec![(
            kind.into(),
            id.into(),
            serde_json::to_vec(value).map_err(|_| "Could not encode feature state")?,
        )])
        .await
    }
    /// All or nothing.
    pub(crate) async fn put_many(
        &self,
        values: Vec<(String, String, Vec<u8>)>,
    ) -> Result<(), String> {
        let mut rows = Vec::new();
        for (kind, id, bytes) in values {
            let binding = feature_binding(&self.namespace, &kind, &id);
            let sealed = self.store.sealer.seal(&binding, &bytes)?;
            let (value, file) = if kind == BYTES {
                // The file comes first: a record never names one that is missing.
                let file = self.store.objects.put(Kind::Publication, sealed).await?;
                (None, Some(file))
            } else {
                (Some(sealed), None)
            };
            rows.push((kind, id, value, file));
        }
        let mut tx = self
            .store
            .db
            .begin()
            .await
            .map_err(failed("Could not begin feature update"))?;
        self.held(&mut tx).await?;
        for (kind, id, value, file) in rows {
            let (sha256, size) = file.map(|file| (file.sha256, file.size)).unzip();
            sqlx::query(
                "INSERT INTO feature_items (namespace, kind, id, value, sha256, size)
                 VALUES ($1,$2,$3,$4,$5,$6) ON CONFLICT (namespace, kind, id) DO UPDATE
                 SET value = excluded.value, sha256 = excluded.sha256, size = excluded.size",
            )
            .bind(&self.namespace)
            .bind(kind)
            .bind(id)
            .bind(value)
            .bind(sha256)
            .bind(size)
            .execute(&mut *tx)
            .await
            .map_err(failed("Could not save feature state"))?;
        }
        tx.commit()
            .await
            .map_err(failed("Could not commit feature state"))
    }
    fn stop_renewing(&mut self) {
        if let Some(renewal) = self.renewal.take() {
            renewal.abort();
        }
    }
    /// Lets the next request in at once.
    pub(crate) async fn release(mut self) {
        self.stop_renewing();
        self.store.give_back(&self.namespace, self.owner).await;
        self.released = true;
    }
}
impl Drop for Lease {
    /// A request that was cut off gives its lease back too.
    fn drop(&mut self) {
        self.stop_renewing();
        if self.released {
            return;
        }
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let (store, namespace, owner) =
                (self.store.clone(), self.namespace.clone(), self.owner);
            runtime.spawn(async move { store.give_back(&namespace, owner).await });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::test_pool, testing::another_copy};

    async fn store() -> FeatureStore {
        let mut store =
            FeatureStore::new(test_pool().await, Objects::memory(), Sealer::new([7; 32]));
        store.patience = Duration::ZERO;
        store
    }
    /// The same records, seen by another copy of the server.
    fn other(store: &FeatureStore) -> FeatureStore {
        FeatureStore {
            db: another_copy(&store.db, 2),
            ..store.clone()
        }
    }
    async fn run_out(store: &FeatureStore) {
        sqlx::query("UPDATE feature_locks SET expires_at = now() - interval '1 second'")
            .execute(&store.db)
            .await
            .unwrap();
    }
    async fn leases(store: &FeatureStore) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM feature_locks")
            .fetch_one(&store.db)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn one_request_at_a_time_works_in_a_place() {
        let here = store().await;
        let mut there = other(&here);
        let lease = here.lease("a").await.unwrap();
        assert_eq!(there.lease("a").await.err().unwrap(), BUSY);
        there.lease("b").await.unwrap().release().await;
        // With patience the other one gets its turn.
        there.patience = Duration::from_secs(10);
        let waiting = tokio::spawn(async move { there.lease("a").await.map(|_| ()) });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!waiting.is_finished());
        lease.release().await;
        waiting.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn an_expired_and_a_lost_lease_change_nothing() {
        let here = store().await;
        let there = other(&here);
        let first = here.lease("a").await.unwrap();
        first.put("kind", "id", &"first").await.unwrap();

        run_out(&here).await;
        assert_eq!(first.put("kind", "id", &"late").await.unwrap_err(), LOST);
        assert_eq!(first.get::<String>("kind", "id").await.unwrap_err(), LOST);

        let second = there.lease("a").await.unwrap();
        assert_eq!(
            second.get::<String>("kind", "id").await.unwrap().unwrap(),
            "first"
        );
        second.put("kind", "id", &"second").await.unwrap();
        assert_eq!(first.put("kind", "id", &"late").await.unwrap_err(), LOST);
        // Giving back what was lost does not take the new one away.
        first.release().await;
        assert_eq!(leases(&here).await, 1);
        assert_eq!(
            second.get::<String>("kind", "id").await.unwrap().unwrap(),
            "second"
        );
    }

    #[tokio::test]
    async fn a_slow_request_keeps_its_lease_and_a_cut_off_one_returns_it() {
        let mut here = store().await;
        here.lease_time = Duration::from_secs(2);
        let there = other(&here);
        let lease = here.lease("a").await.unwrap();
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert_eq!(there.lease("a").await.err().unwrap(), BUSY);
        lease.put("kind", "id", &1).await.unwrap();
        drop(lease);
        for _ in 0..100 {
            if leases(&here).await == 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the lease was not given back");
    }

    #[tokio::test]
    async fn large_contents_are_sealed_in_the_bucket_and_old_values_still_open() {
        let here = store().await;
        let lease = here.lease("a").await.unwrap();
        let bytes = b"private bundle".to_vec();
        lease
            .put_many(vec![
                (BYTES.into(), "1".into(), bytes.clone()),
                ("publication".into(), "1".into(), b"{}".to_vec()),
            ])
            .await
            .unwrap();
        let (value, sha256, size): (Option<Vec<u8>>, String, i64) =
            sqlx::query_as("SELECT value, sha256, size FROM feature_items WHERE kind = $1")
                .bind(BYTES)
                .fetch_one(&here.db)
                .await
                .unwrap();
        assert!(value.is_none());
        let sealed = here
            .objects
            .get(Kind::Publication, &Stored { sha256, size })
            .await
            .unwrap();
        assert!(!sealed.windows(7).any(|part| part == b"private"));
        assert_eq!(lease.get_bytes(BYTES, "1").await.unwrap().unwrap(), bytes);
        // As move-data may bring it: sealed long ago, with the value in the row.
        let old = here
            .sealer
            .seal(&feature_binding("a", "publication", "old"), b"\"old\"")
            .unwrap();
        sqlx::query("INSERT INTO feature_items (namespace, kind, id, value) VALUES ('a','publication','old',$1)")
            .bind(old)
            .execute(&here.db)
            .await
            .unwrap();
        assert_eq!(
            lease.get::<String>("publication", "old").await.unwrap(),
            Some("old".into())
        );
        assert!(
            lease
                .get_bytes("publication", "new")
                .await
                .unwrap()
                .is_none()
        );
    }
}
