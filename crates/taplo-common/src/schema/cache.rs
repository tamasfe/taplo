use anyhow::anyhow;
use arc_swap::ArcSwap;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha1::{Digest, Sha1};
use std::{num::NonZeroUsize, path::PathBuf, sync::Arc, time::Duration};
use time::OffsetDateTime;
use url::Url;

use crate::{environment::Environment, LruCache};

pub const DEFAULT_LRU_CACHE_EXPIRATION_TIME: Duration = Duration::from_secs(60);
pub const DEFAULT_CACHE_EXPIRATION_TIME: Duration = Duration::from_secs(60 * 10);

#[derive(Clone)]
pub struct Cache<E: Environment> {
    env: E,
    expiration_times: Arc<ArcSwap<(Duration, Duration)>>,
    lru_expires_by: Arc<Mutex<OffsetDateTime>>,
    schemas: Arc<Mutex<LruCache<Url, Arc<Value>>>>,
    cache_path: Arc<ArcSwap<Option<PathBuf>>>,
}

impl<E: Environment> Cache<E> {
    pub fn new(env: E) -> Self {
        Self {
            expiration_times: Arc::new(ArcSwap::new(Arc::new((
                DEFAULT_LRU_CACHE_EXPIRATION_TIME,
                DEFAULT_CACHE_EXPIRATION_TIME,
            )))),
            lru_expires_by: Arc::new(Mutex::new(env.now() + DEFAULT_LRU_CACHE_EXPIRATION_TIME)),
            env,
            schemas: Arc::new(Mutex::new(LruCache::with_hasher(
                NonZeroUsize::new(10).unwrap(),
                ahash::RandomState::new(),
            ))),
            cache_path: Default::default(),
        }
    }

    pub fn get_schema(&self, url: &Url) -> Option<Arc<Value>> {
        self.schemas.lock().get(url).cloned()
    }

    pub fn contains_schema(&self, url: &Url) -> bool {
        self.schemas.lock().contains(url)
    }

    pub fn set_cache_path(&self, path: Option<PathBuf>) {
        self.cache_path.swap(Arc::new(path));
    }

    pub async fn load(
        &self,
        value_url: &Url,
        include_expired: bool,
    ) -> Result<Arc<Value>, anyhow::Error> {
        let now = self.env.now();

        // We invalidate the in-memory cache at a regular interval.
        if self.lru_expired() {
            self.schemas.lock().clear();
        }

        if let Some(s) = self.schemas.lock().get(value_url) {
            return Ok(s.clone());
        }

        match &**self.cache_path.load() {
            Some(cache_path) => {
                let file_name = cache_hash(value_url);
                let p = cache_path.join(file_name);
                let schema: CachedJson = serde_json::from_slice(&self.env.read_file(&p).await?)?;

                if !include_expired && schema.expires_by < now {
                    return Err(anyhow!("document expired"));
                }

                let s = Arc::new(schema.value);
                self.schemas.lock().put(value_url.clone(), s.clone());
                Ok(s)
            }
            None => Err(anyhow!("cache path not set")),
        }
    }

    pub async fn store(&self, url: Url, value: Arc<Value>) -> Result<(), anyhow::Error> {
        self.schemas.lock().put(url.clone(), value.clone());
        self.save(url, value).await
    }

    pub async fn save(&self, url: Url, value: Arc<Value>) -> Result<(), anyhow::Error> {
        let etag = self
            .load_document(&url)
            .await
            .ok()
            .filter(|cached| cached.value == *value)
            .and_then(|cached| cached.etag);
        self.save_with_etag(url, value, etag).await
    }

    pub(crate) async fn store_with_etag(
        &self,
        url: Url,
        value: Arc<Value>,
        etag: Option<String>,
    ) -> Result<(), anyhow::Error> {
        self.schemas.lock().put(url.clone(), value.clone());
        self.save_with_etag(url, value, etag).await
    }

    pub(crate) async fn save_with_etag(
        &self,
        url: Url,
        value: Arc<Value>,
        etag: Option<String>,
    ) -> Result<(), anyhow::Error> {
        let expires_by = self.env.now() + self.expiration_times.load().1;

        match &**self.cache_path.load() {
            Some(cache_path) => {
                let file_name = cache_hash(&url);
                let p = cache_path.join(file_name);
                let bytes = serde_json::to_vec(&CachedJson {
                    expires_by,
                    url,
                    etag,
                    value: (*value).clone(),
                })?;
                self.env.write_file(&p, &bytes).await?;
                Ok(())
            }
            None => Err(anyhow!("cache path not set")),
        }
    }

    async fn load_document(&self, url: &Url) -> Result<CachedJson, anyhow::Error> {
        let cache_path = self.cache_path.load();
        let path = cache_path
            .as_ref()
            .as_ref()
            .ok_or_else(|| anyhow!("cache path not set"))?
            .join(cache_hash(url));
        Ok(serde_json::from_slice(&self.env.read_file(&path).await?)?)
    }

    pub(crate) async fn fetch_json(
        &self,
        http: &reqwest::Client,
        url: &Url,
    ) -> Result<(Value, Option<String>), anyhow::Error> {
        let cached = self.load_document(url).await.ok();
        let mut request = http.get(url.clone());
        if let Some(etag) = cached.as_ref().and_then(|cached| cached.etag.as_ref()) {
            request = request.header(reqwest::header::IF_NONE_MATCH, etag);
        }
        let response = request.send().await?.error_for_status()?;
        let etag = response
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|etag| etag.to_str().ok())
            .map(str::to_owned);
        if response.status() == reqwest::StatusCode::NOT_MODIFIED {
            let cached = cached.ok_or_else(|| anyhow!("304 response without a cached document"))?;
            return Ok((cached.value, etag.or(cached.etag)));
        }
        Ok((response.json().await?, etag))
    }

    pub fn is_cache_path_set(&self) -> bool {
        self.cache_path.load().is_some()
    }

    pub fn set_expiration_times(&self, mem: Duration, disk: Duration) {
        self.expiration_times.store(Arc::new((mem, disk)));
    }

    /// Reports whether the LRU cache is expired, and also resets
    /// the expiration timer in that case.
    pub fn lru_expired(&self) -> bool {
        let now = self.env.now();
        let expires_by = *self.lru_expires_by.lock();
        let expired = expires_by < now;
        if expired {
            *(self.lru_expires_by.lock()) = now + self.expiration_times.load().0;
        }
        expired
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedJson {
    pub expires_by: OffsetDateTime,
    pub url: Url,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    pub value: Value,
}

fn cache_hash(url: &Url) -> String {
    let mut hasher = Sha1::new();
    hasher.update(url.as_str().as_bytes());
    hex::encode(&hasher.finalize()[..])
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use crate::{environment::native::NativeEnvironment, schema::Schemas};
    use serde_json::json;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
        time::{Instant, SystemTime, UNIX_EPOCH},
    };

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join(format!(
                    "schema-cache-{}-{}",
                    std::process::id(),
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap()
                        .as_nanos()
                ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn schema_conditional_get() {
        conditional_get(false);
    }

    #[test]
    fn catalog_conditional_get() {
        conditional_get(true);
    }

    #[test]
    fn cache_without_etag() {
        let document: CachedJson = serde_json::from_value(json!({
            "expires_by": serde_json::to_value(OffsetDateTime::UNIX_EPOCH).unwrap(),
            "url": "https://example.com/schema.json",
            "value": {"type": "string"}
        }))
        .unwrap();
        assert_eq!(document.etag, None);
        assert_eq!(document.value, json!({"type": "string"}));
    }

    #[test]
    fn local_files() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let directory = TestDirectory::new();
            let schemas = Schemas::new(NativeEnvironment::new(), reqwest::Client::new());
            for (name, value) in [
                ("schema.json", json!({"type": "string"})),
                ("catalog.json", json!({"schemas": []})),
            ] {
                let path = directory.0.join(name);
                let url = Url::from_file_path(&path).unwrap();
                std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
                if value.get("schemas").is_some() {
                    schemas.associations().add_from_catalog(&url).await.unwrap();
                } else {
                    assert_eq!(*schemas.load_schema(&url).await.unwrap(), value);
                }
            }
        });
    }

    fn conditional_get(catalog: bool) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let directory = TestDirectory::new();
            let first = if catalog {
                json!({
                    "$schema": super::super::associations::SCHEMA_STORE_CATALOG_SCHEMA_URL,
                    "schemas": [{"url": "https://example.com/first.json", "fileMatch": ["foo.toml"]}]
                })
            } else {
                json!({"type": "string"})
            };
            let second = if catalog {
                json!({
                    "$schema": super::super::associations::SCHEMA_STORE_CATALOG_SCHEMA_URL,
                    "schemas": [{"url": "https://example.com/second.json", "fileMatch": ["bar.toml"]}]
                })
            } else {
                json!({"type": "number"})
            };
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let url: Url = format!("http://{}/document.json", listener.local_addr().unwrap())
                .parse()
                .unwrap();
            let responses = [
                ("200 OK", Some("W/\"first\""), first.to_string()),
                ("304 Not Modified", Some("\"revalidated\""), String::new()),
                ("200 OK", None, second.to_string()),
                ("200 OK", Some("\"second\""), second.to_string()),
                ("304 Not Modified", None, String::new()),
                ("500 Internal Server Error", None, "unavailable".to_owned()),
            ];
            let server = thread::spawn(move || {
                let mut validators = Vec::new();
                for (status, etag, body) in responses {
                    let deadline = Instant::now() + Duration::from_secs(10);
                    let mut stream = loop {
                        match listener.accept() {
                            Ok((stream, _)) => break stream,
                            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                                assert!(Instant::now() < deadline, "request timed out");
                                thread::sleep(Duration::from_millis(1));
                            }
                            Err(error) => panic!("{error}"),
                        }
                    };
                    stream.set_nonblocking(false).unwrap();
                    stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut validator = None;
                    loop {
                        let mut line = String::new();
                        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                        if line == "\r\n" {
                            break;
                        }
                        if let Some((name, value)) = line.split_once(':') {
                            if name.eq_ignore_ascii_case("if-none-match") {
                                validator = Some(value.trim().to_owned());
                            }
                        }
                    }
                    validators.push(validator);
                    write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n", body.len()).unwrap();
                    if let Some(etag) = etag {
                        write!(stream, "ETag: {etag}\r\n").unwrap();
                    }
                    write!(stream, "\r\n{body}").unwrap();
                }
                validators
            });

            let schemas = Schemas::new(
                NativeEnvironment::new(),
                reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(10)).build().unwrap(),
            );
            let cache = schemas.cache();
            cache.set_cache_path(Some(directory.0.clone()));
            let initial = load(&schemas, &url, catalog).await;
            if catalog {
                assert_eq!(initial["schemas"][0]["fileMatch"], json!(["**/foo.toml"]));
            } else {
                assert_eq!(initial, first);
            }
            let original = cache.load_document(&url).await.unwrap();
            assert_eq!(original.etag.as_deref(), Some("W/\"first\""));
            assert_eq!(load(&schemas, &url, catalog).await, initial);

            expire(cache, &url, false).await;
            assert_eq!(load(&schemas, &url, catalog).await, initial);
            let revalidated = cache.load_document(&url).await.unwrap();
            assert!(revalidated.expires_by > cache.env.now());
            assert_eq!(revalidated.etag.as_deref(), Some("\"revalidated\""));
            assert_eq!(load(&schemas, &url, catalog).await, initial);
            if !catalog {
                schemas.add_schema(&url, Arc::new(initial.clone())).await;
                assert_eq!(cache.load_document(&url).await.unwrap().etag, revalidated.etag);
            }

            expire(cache, &url, false).await;
            let changed = load(&schemas, &url, catalog).await;
            assert_ne!(changed, initial);
            assert_eq!(cache.load_document(&url).await.unwrap().etag, None);

            expire(cache, &url, true).await;
            assert_eq!(load(&schemas, &url, catalog).await, changed);
            expire(cache, &url, false).await;
            assert_eq!(load(&schemas, &url, catalog).await, changed);
            assert_eq!(cache.load_document(&url).await.unwrap().etag.as_deref(), Some("\"second\""));

            expire(cache, &url, false).await;
            let expired = cache.load_document(&url).await.unwrap().expires_by;
            assert_eq!(load(&schemas, &url, catalog).await, changed);
            assert_eq!(cache.load_document(&url).await.unwrap().expires_by, expired);
            assert_eq!(server.join().unwrap(), vec![
                None,
                Some("W/\"first\"".to_owned()),
                Some("\"revalidated\"".to_owned()),
                None,
                Some("\"second\"".to_owned()),
                Some("\"second\"".to_owned()),
            ]);
        });
    }

    async fn load(schemas: &Schemas<NativeEnvironment>, url: &Url, catalog: bool) -> Value {
        if catalog {
            schemas.associations().add_from_catalog(url).await.unwrap();
            schemas.cache().load_document(url).await.unwrap().value
        } else {
            (*schemas.load_schema(url).await.unwrap()).clone()
        }
    }

    async fn expire(cache: &Cache<NativeEnvironment>, url: &Url, legacy: bool) {
        let mut document = cache.load_document(url).await.unwrap();
        document.expires_by = cache.env.now() - Duration::from_secs(1);
        let mut value = serde_json::to_value(document).unwrap();
        if legacy {
            value.as_object_mut().unwrap().remove("etag");
        }
        let cache_path = cache.cache_path.load();
        let path = cache_path.as_ref().as_ref().unwrap().join(cache_hash(url));
        cache
            .env
            .write_file(&path, &serde_json::to_vec(&value).unwrap())
            .await
            .unwrap();
        cache.schemas.lock().clear();
    }
}
