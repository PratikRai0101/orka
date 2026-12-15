const SCHEME: &str = "orka";

#[cfg(any(target_os = "macos", test))]
pub fn route_opened(urls: &[tauri::Url], current: &str) -> (bool, Option<String>) {
    let mut reveal = false;
    let mut routing_error = None;
    for url in urls
        .iter()
        .filter(|url| url.scheme() == SCHEME && url.host_str() != Some("env"))
    {
        match crate::auth::callback_profile(url.as_str()) {
            Ok(owner) => {
                if let Err(error) =
                    crate::profiles::deliver_auth_callback(&owner, url.as_str(), current)
                {
                    routing_error.get_or_insert(error);
                    reveal = true;
                } else {
                    reveal |= owner == current;
                }
            }
            Err(_) => reveal = true,
        }
    }
    (reveal, routing_error)
}

#[cfg(any(not(target_os = "macos"), test))]
pub(crate) fn startup_link(arguments: &[String]) -> Option<tauri::Url> {
    let [_, raw] = arguments else { return None };
    if raw.len() > 8192 {
        return None;
    }
    let url = tauri::Url::parse(raw).ok()?;
    if url.scheme() != SCHEME
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || !matches!(
            url.host_str(),
            Some("auth" | "join" | "project" | "connectors")
        )
    {
        return None;
    }
    Some(url)
}

#[cfg(test)]
mod tests {
    fn urls(raw: &[&str]) -> Vec<tauri::Url> {
        raw.iter()
            .map(|url| url.parse().expect("Test URL"))
            .collect()
    }

    #[test]
    fn startup_links_require_one_supported_argument() {
        let args = |raw: &str| ["orka".to_owned(), raw.to_owned()];
        assert!(super::startup_link(&args("orka://join/token")).is_some());
        assert!(super::startup_link(&args("orka://auth/callback?profile=test")).is_some());
        assert!(super::startup_link(&args("https://example.com")).is_none());
        assert!(super::startup_link(&args("orka://unknown/token")).is_none());
        assert!(super::startup_link(&args("orka://env/project/set")).is_none());
        assert!(super::startup_link(&args("orka://user@join/token")).is_none());
        let mut extra = args("orka://join/token").to_vec();
        extra.push("extra".into());
        assert!(super::startup_link(&extra).is_none());
    }

    #[test]
    fn only_orka_links_can_reveal_this_profile() {
        let reveals = |raw: &[&str], current| super::route_opened(&urls(raw), current).0;
        let join = "orka://join/token?server=https%3A%2F%2Forka.example";
        assert!(reveals(&[join], "default"));
        assert!(reveals(&[join], "alice"));
        assert!(reveals(&["orka://auth/other?code=c"], "alice"));
        assert!(reveals(
            &["orka://auth/callback?profile=bob&profile=alice"],
            "alice"
        ));
        assert!(!reveals(&[], "default"));
        assert!(!reveals(&["orka://env/project/set"], "default"));
        assert!(!reveals(
            &["https://orka.example/join/token", "http://orka.example/"],
            "default"
        ));
    }
}
