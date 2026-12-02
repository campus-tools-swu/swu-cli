#[async_trait::async_trait]
pub trait Notifier: Send + Sync {
    fn name(&self) -> &'static str;
    async fn send(&self, title: &str, body: &str) -> Result<(), crate::SwuError>;
}
