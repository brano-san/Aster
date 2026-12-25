use russh_sftp::client::{fs::ReadDir, SftpSession};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;

const LISTING_LIMIT: Duration = Duration::from_secs(5 * 60);

#[derive(Clone)]
pub(super) struct Directories {
    session: Arc<SftpSession>,
    navigation: Arc<Semaphore>,
    trees: Arc<Semaphore>,
}

impl Directories {
    pub fn new(session: Arc<SftpSession>) -> Self {
        Self { session, navigation: Arc::new(Semaphore::new(1)), trees: Arc::new(Semaphore::new(2)) }
    }

    pub async fn list(&self, path: &str) -> Result<ReadDir, String> {
        self.read(path, &self.navigation).await
    }

    pub async fn tree(&self, path: &str) -> Result<ReadDir, String> {
        self.read(path, &self.trees).await
    }

    async fn read(&self, path: &str, budget: &Arc<Semaphore>) -> Result<ReadDir, String> {
        let permit = budget.clone().acquire_owned().await.map_err(|e| e.to_string())?;
        let path = path.to_owned();
        let session = self.session.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let result = tokio::time::timeout(LISTING_LIMIT, session.read_dir(path)).await;
            match result {
                Ok(Ok(entries)) => Ok(entries),
                Ok(Err(e)) if !crate::sftp_publish::uncertain(&e) => Err(e.to_string()),
                error => {
                    let _ = session.close().await;
                    Err(match error {
                        Ok(Err(e)) => e.to_string(),
                        _ => "SFTP directory read timed out".to_owned(),
                    })
                }
            }
        }).await.map_err(|e| e.to_string())?
    }
}
