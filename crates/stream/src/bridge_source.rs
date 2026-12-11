use ytm_core::bridge::BridgeHandle;
use ytm_core::models::ResolvedStream;

use crate::resolver::{PrimarySource, SourceError};

pub struct BridgeSource {
    bridge: BridgeHandle,
}

impl BridgeSource {
    pub fn new(bridge: BridgeHandle) -> Self {
        Self { bridge }
    }
}

impl PrimarySource for BridgeSource {
    async fn resolve(&self, video_id: &str) -> Result<ResolvedStream, SourceError> {
        Ok(self.bridge.resolve_stream(video_id).await?)
    }

    async fn refresh(&self) -> Result<(), SourceError> {
        Ok(self.bridge.refresh_session().await?)
    }
}
