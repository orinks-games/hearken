impl super::Online {
    /// Open a live world on this account's own server. A world name cannot
    /// supply a different origin or put credentials into a URL.
    pub fn join_world(
        &self,
        world: &str,
    ) -> Result<hearken_rooms::live::LiveClient, hearken_rooms::live::LiveError> {
        use hearken_rooms::live::{LiveClient, LiveError};
        if world.is_empty()
            || world.len() > 64
            || !world
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(LiveError::InvalidEndpoint);
        }
        let base = self
            .config
            .as_ref()
            .filter(|c| c.url_allowed())
            .ok_or(LiveError::InvalidEndpoint)?;
        let url = base.url.trim_end_matches('/');
        if url.contains(['?', '#']) {
            return Err(LiveError::InvalidEndpoint);
        }
        let (scheme, rest) = url.split_once("://").ok_or(LiveError::InvalidEndpoint)?;
        let ws = match scheme {
            "https" => "wss",
            "http" => "ws",
            _ => return Err(LiveError::InvalidEndpoint),
        };
        LiveClient::connect(
            &format!("{ws}://{rest}/live/{world}"),
            self.token().ok_or(LiveError::Unauthorized)?,
        )
    }
}
