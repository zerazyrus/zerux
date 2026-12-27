//! A certificate for the host name of each computer, from Let's Encrypt. The web server in front
//! reads `<host>.pem`, which holds the chain and the key, at each connection.

use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use instant_acme::{Account, AuthorizationStatus, ChallengeType, Identifier, LetsEncrypt, NewAccount, NewOrder, OrderStatus, RetryPolicy};

/// They last 90 days.
const RENEW_AFTER: Duration = Duration::from_secs(60 * 86_400);
/// Let's Encrypt refuses a name that failed five times within an hour.
const RETRY_AFTER: Duration = Duration::from_secs(30 * 60);

pub struct Certificates {
    dir: PathBuf,
    account: PathBuf,
    /// What to answer for the token of a challenge.
    answers: Mutex<HashMap<String, String>>,
    failed: Mutex<HashMap<String, Instant>>,
}

type Failure = Box<dyn std::error::Error + Send + Sync>;

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Replaces the file in one step, readable by its owner and, with `group`, the web server's group.
fn write(path: &Path, text: &str, group: bool) -> io::Result<()> {
    let staged = path.with_extension("new");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    let mode = if group { 0o640 } else { 0o600 };
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, mode);
    let mut file = options.open(&staged)?;
    #[cfg(unix)]
    file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(mode))?;
    #[cfg(not(unix))]
    let _ = group;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    std::fs::rename(staged, path)
}

impl Certificates {
    pub fn new(dir: PathBuf, data_dir: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(&dir)?;
        Ok(Certificates { dir, account: data_dir.join("acme-account.json"), answers: Mutex::default(), failed: Mutex::default() })
    }

    fn path(&self, host: &str) -> PathBuf {
        self.dir.join(format!("{host}.pem"))
    }

    pub fn exists(&self, host: &str) -> bool {
        self.path(host).is_file()
    }

    pub fn answer(&self, token: &str) -> Option<String> {
        lock(&self.answers).get(token).cloned()
    }

    /// Gets a certificate for the host if it has none or an old one. Whether there is a new one.
    pub async fn ensure(&self, host: &str) -> bool {
        let age = std::fs::metadata(self.path(host)).and_then(|meta| meta.modified()).ok().and_then(|at| at.elapsed().ok());
        if age.is_some_and(|age| age < RENEW_AFTER) || lock(&self.failed).get(host).is_some_and(|at| at.elapsed() < RETRY_AFTER) {
            return false;
        }
        match self.order(host).await {
            Ok(()) => {
                lock(&self.failed).remove(host);
                true
            }
            Err(error) => {
                eprintln!("no certificate for {host}: {error}");
                lock(&self.failed).insert(host.to_owned(), Instant::now());
                false
            }
        }
    }

    async fn account(&self) -> Result<Account, Failure> {
        if let Ok(saved) = std::fs::read(&self.account) {
            return Ok(Account::builder()?.from_credentials(serde_json::from_slice(&saved)?).await?);
        }
        let new = NewAccount { contact: &[], terms_of_service_agreed: true, only_return_existing: false };
        let (account, credentials) = Account::builder()?.create(&new, LetsEncrypt::Production.url().to_owned(), None).await?;
        write(&self.account, &serde_json::to_string(&credentials)?, false)?;
        Ok(account)
    }

    async fn order(&self, host: &str) -> Result<(), Failure> {
        let names = [Identifier::Dns(host.to_owned())];
        let mut order = self.account().await?.new_order(&NewOrder::new(&names)).await?;
        let mut tokens = Vec::new();
        let mut authorizations = order.authorizations();
        while let Some(authorization) = authorizations.next().await {
            let mut authorization = authorization?;
            if authorization.status == AuthorizationStatus::Valid {
                continue;
            }
            let mut challenge = authorization.challenge(ChallengeType::Http01).ok_or("the name cannot be proven over HTTP")?;
            let answer = challenge.key_authorization().as_str().to_owned();
            lock(&self.answers).insert(challenge.token.clone(), answer);
            tokens.push(challenge.token.clone());
            challenge.set_ready().await?;
        }
        let ready = order.poll_ready(&RetryPolicy::default()).await;
        lock(&self.answers).retain(|token, _| !tokens.contains(token));
        let status = ready?;
        if status != OrderStatus::Ready {
            return Err(format!("the order is {status:?}; port 80 of {host} has to reach this service").into());
        }
        let key = order.finalize().await?;
        let chain = order.poll_certificate(&RetryPolicy::default()).await?;
        write(&self.path(host), &format!("{chain}\n{key}"), true)?;
        Ok(())
    }
}
