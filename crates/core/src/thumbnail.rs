//! Shared artwork URL allow-list and sizing policy.
fn resizable_host(host: &str) -> bool {
    host == "yt3.ggpht.com"
        || host == "yt3.googleusercontent.com"
        || host
            .strip_suffix(".googleusercontent.com")
            .is_some_and(|h| matches!(h.as_bytes(), [b'l', b'h', b'3'..=b'9']))
}

fn fixed_host(host: &str) -> bool {
    host == "i.ytimg.com"
        || host
            .strip_suffix(".ytimg.com")
            .is_some_and(|h| matches!(h.as_bytes(), [b'i', b'1'..=b'9']))
}

/// The URL to download for a `w × h` box, or None if this URL must not be fetched.
pub fn sized_url(url: &str, w: u32, h: u32) -> Option<String> {
    if !(1..=4096).contains(&w) || !(1..=4096).contains(&h) {
        return None;
    }
    let mut parsed = url::Url::parse(url).ok()?;
    if parsed.scheme() != "https"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port().is_some()
    {
        return None;
    }
    let host = parsed.host_str()?.to_ascii_lowercase();
    if fixed_host(&host)
        || (host == "music.youtube.com" && parsed.path().starts_with("/image/mixart"))
        || (host == "www.gstatic.com" && parsed.path().starts_with("/youtube/"))
    {
        return Some(parsed.into());
    }
    if !resizable_host(&host) {
        return None;
    }
    let path = parsed.path().to_owned();
    let base = match path.rfind('=') {
        Some(i) if i > path.rfind('/').unwrap_or(0) => &path[..i],
        _ => path.as_str(),
    };
    parsed.set_path(&format!("{base}=w{w}-h{h}-l90-rj"));
    parsed.set_query(None);
    Some(parsed.into())
}
