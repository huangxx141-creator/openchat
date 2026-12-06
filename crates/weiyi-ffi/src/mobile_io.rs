use super::{dispatch_command, mobile::Backend};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::{Arc, Mutex, mpsc};
use weiyi_core::WeiYiClient;

#[derive(Clone, PartialEq, Eq, Hash)]
enum Job {
    Sync,
    Health(String),
}

#[derive(Default)]
struct Status {
    queued: HashSet<(u64, Job)>,
    failed: Option<(u64, bool)>,
}

pub(super) struct MobileIo {
    sender: mpsc::SyncSender<(u64, Job)>,
    status: Arc<Mutex<Status>>,
}

impl MobileIo {
    pub fn new(client: Arc<Mutex<WeiYiClient>>) -> std::io::Result<Self> {
        let (sender, rx) = mpsc::sync_channel::<(u64, Job)>(8);
        let status = Arc::new(Mutex::new(Status::default()));
        let done = status.clone();
        let weak = Arc::downgrade(&client);
        std::thread::Builder::new()
            .name("openchat-io".into())
            .spawn(move || {
                while let Ok((generation, job)) = rx.recv() {
                    let Some(client) = weak.upgrade() else { break };
                    let failed = match &job {
                        Job::Sync => WeiYiClient::sync_shared(&client, generation)
                            .map(|r| !r.relay_errors.is_empty())
                            .unwrap_or(true),
                        Job::Health(id) => {
                            WeiYiClient::health_shared(&client, generation, Some(id)).is_err()
                        }
                    };
                    let Ok(mut s) = done.lock() else { break };
                    if job == Job::Sync {
                        s.failed = Some((generation, failed));
                    }
                    s.queued.remove(&(generation, job));
                }
            })?;
        Ok(Self { sender, status })
    }
    fn request(&self, generation: u64, job: Job) -> Result<Value, String> {
        let mut s = self.status.lock().map_err(|_| "同步队列不可用")?;
        let key = (generation, job);
        if !s.queued.contains(&key) {
            self.sender
                .try_send(key.clone())
                .map_err(|_| "同步请求较多，请稍后再试")?;
            s.queued.insert(key);
        }
        let errors = if s.failed == Some((generation, true)) {
            vec!["驿站暂不可达"]
        } else {
            vec![]
        };
        Ok(json!({"pending":true,"relay_errors":errors}))
    }
}

pub(super) struct ViewBackend<'a> {
    pub client: &'a mut WeiYiClient,
    pub io: &'a MobileIo,
}
impl Backend for ViewBackend<'_> {
    fn call(&mut self, cmd: &str, args: Value) -> Result<Value, String> {
        match cmd {
            "sync_now" => self.io.request(self.client.io_generation(), Job::Sync),
            "check_relay_health" => self.io.request(
                self.client.io_generation(),
                Job::Health(args["relay_id"].as_str().ok_or("缺少驿站")?.into()),
            ),
            _ => dispatch_command(self.client, cmd, &args).map_err(|e| e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use weiyi_core::{
        KeystoreSecurityLevel, SqlCipherKey, StaticMasterKeyProvider, WeiYiClientConfig,
    };
    #[test]
    fn mobile_sync_goes_through_worker_not_ui_dispatch() {
        let dir = tempfile::tempdir().unwrap();
        let client = Arc::new(Mutex::new(
            WeiYiClient::open(
                WeiYiClientConfig::new(dir.path().join("db"), false),
                &StaticMasterKeyProvider::new(
                    SqlCipherKey::generate(),
                    KeystoreSecurityLevel::TestMemory,
                ),
            )
            .unwrap(),
        ));
        let io = MobileIo::new(client.clone()).unwrap();
        let mut locked = client.lock().unwrap();
        let mut backend = ViewBackend {
            client: &mut locked,
            io: &io,
        };
        assert_eq!(
            backend.call("sync_now", json!({})).unwrap()["pending"],
            true
        );
        assert_eq!(
            backend.call("sync_now", json!({})).unwrap()["pending"],
            true
        );
        assert_eq!(io.status.lock().unwrap().queued.len(), 1);
        assert!(backend.call("get_identity", json!({})).unwrap()["identity"].is_null());
        drop(locked);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !io.status.lock().unwrap().queued.is_empty() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
    }
}
