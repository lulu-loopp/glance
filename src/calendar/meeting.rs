//! Meeting links found in an event: a video meeting's address, for the event's 加入 button. Found where calendars put
//! them (a provider's conference data first, then the place, then the notes), only `https` links of the services Glance
//! knows, so a button never opens anything else.

/// The services whose meetings are joined from an event.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Service {
    Zoom,
    Tencent,
    Teams,
    Meet,
    Feishu,
}

impl Service {
    /// Its name as the UI shows it.
    pub fn name(self, zh: bool) -> &'static str {
        match self {
            Service::Zoom => "Zoom",
            Service::Tencent => {
                if zh {
                    "腾讯会议"
                } else {
                    "Tencent Meeting"
                }
            }
            Service::Teams => "Teams",
            Service::Meet => "Google Meet",
            Service::Feishu => {
                if zh {
                    "飞书会议"
                } else {
                    "Lark Meetings"
                }
            }
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Meeting {
    pub service: Service,
    pub url: String,
}

/// The service of `host` (lower case) for a link whose path is `path`, where a meeting is joined there.
fn service_of(host: &str, path: &str) -> Option<Service> {
    let under = |domain: &str| host == domain || host.ends_with(&format!(".{domain}"));
    if (under("zoom.us") || under("zoom.com") || under("zoom.com.cn")) && (path.starts_with("/j/") || path.starts_with("/my/") || path.starts_with("/w/") || path.starts_with("/s/")) {
        return Some(Service::Zoom);
    }
    if under("meeting.tencent.com") || under("voovmeeting.com") {
        return (path.starts_with("/dm/") || path.starts_with("/p/") || path.starts_with("/s/") || path.starts_with("/l/")).then_some(Service::Tencent);
    }
    if under("teams.microsoft.com") || under("teams.live.com") {
        return (path.starts_with("/l/meetup-join") || path.starts_with("/meet/") || path.starts_with("/l/meet")).then_some(Service::Teams);
    }
    if host == "meet.google.com" {
        return (path.len() > 1).then_some(Service::Meet);
    }
    if (under("vc.feishu.cn") || under("vc.larksuite.com")) && path.starts_with("/j/") {
        return Some(Service::Feishu);
    }
    None
}

/// The first meeting link in `texts`, looked through in order (each may be plain text or HTML).
pub fn find(texts: &[&str]) -> Option<Meeting> {
    texts.iter().find_map(|text| links(text).find_map(|url| meeting_of(&url)))
}

/// The meeting `url` is, if it is an `https` link to one.
pub fn meeting_of(url: &str) -> Option<Meeting> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("HTTPS://"))?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    // No user name in it (`https://zoom.us@elsewhere/`), and no other port than the default.
    if authority.contains('@') {
        return None;
    }
    let host = match authority.split_once(':') {
        Some((host, port)) if port == "443" => host,
        Some(_) => return None,
        None => authority,
    }
    .to_ascii_lowercase();
    let path_end = rest[end..].find(['?', '#']).map_or(rest.len(), |p| end + p);
    let path = &rest[end..path_end];
    let service = service_of(&host, if path.is_empty() { "/" } else { path })?;
    Some(Meeting { service, url: format!("https://{}", rest) })
}

/// Whether `place` holds nothing but the link `meeting` is joined by (as an invitation writes it where the place goes):
/// shown as the meeting, not as a place too.
pub fn only_link(place: &str, meeting: &Meeting) -> bool {
    let place = place.trim();
    links(place).next().is_some_and(|link| link == place && meeting_of(&link).as_ref() == Some(meeting))
}

/// The `https` links in `text`: up to the first character a link cannot hold unescaped, or the quote, bracket or
/// angle that closes it (HTML attributes, Markdown, prose), its last full stop or comma left out.
fn links(text: &str) -> impl Iterator<Item = String> + '_ {
    let lower = text.to_ascii_lowercase();
    let starts: Vec<usize> = lower.match_indices("https://").map(|(at, _)| at).collect();
    starts.into_iter().map(move |at| {
        let rest = &text[at..];
        let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')' | ']' | '}' | '|' | '\\' | '`') || !c.is_ascii()).unwrap_or(rest.len());
        rest[..end].trim_end_matches(['.', ',', ';', ':', '!', '?']).replace("&amp;", "&")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A place that is the meeting's link alone is the meeting's; one that says more, or links elsewhere, is a place.
    #[test]
    fn a_place_that_is_the_meeting_s_link_alone_is_the_meeting_s() {
        let meeting = meeting_of("https://meeting.tencent.com/dm/AbCdEf").unwrap();
        assert!(only_link("https://meeting.tencent.com/dm/AbCdEf", &meeting));
        assert!(only_link("  https://meeting.tencent.com/dm/AbCdEf ", &meeting));
        assert!(!only_link("3 楼会议室 https://meeting.tencent.com/dm/AbCdEf", &meeting));
        assert!(!only_link("https://zoom.us/j/123456789", &meeting));
        assert!(!only_link("3 楼会议室", &meeting));
    }

    #[test]
    fn each_service_is_found_where_calendars_put_it() {
        let zoom = find(&["Room 3", "Join: https://us02web.zoom.us/j/8123456789?pwd=abc. Passcode 1"]).unwrap();
        assert_eq!(zoom.service, Service::Zoom);
        assert_eq!(zoom.url, "https://us02web.zoom.us/j/8123456789?pwd=abc");
        let tencent = find(&["<a href=\"https://meeting.tencent.com/dm/AbCdEf\">点击加入</a>"]).unwrap();
        assert_eq!((tencent.service, tencent.url.as_str()), (Service::Tencent, "https://meeting.tencent.com/dm/AbCdEf"));
        let teams = find(&["https://teams.microsoft.com/l/meetup-join/19%3ameeting_x%40thread.v2/0?context=%7b%7d&amp;a=1"]).unwrap();
        assert_eq!(teams.service, Service::Teams);
        assert!(teams.url.ends_with("context=%7b%7d&a=1"));
        assert_eq!(find(&["https://meet.google.com/abc-defg-hij"]).unwrap().service, Service::Meet);
        assert_eq!(find(&["飞书：https://vc.feishu.cn/j/123456789"]).unwrap().service, Service::Feishu);
    }

    #[test]
    fn only_meetings_at_their_services_are_taken() {
        assert_eq!(find(&["http://zoom.us/j/1"]), None);
        assert_eq!(find(&["https://zoom.us.example.com/j/1"]), None);
        assert_eq!(find(&["https://zoom.us@evil.example/j/1"]), None);
        assert_eq!(find(&["https://zoom.us:8443/j/1"]), None);
        assert_eq!(find(&["https://zoom.us/pricing"]), None);
        assert_eq!(find(&["https://meet.google.com/"]), None);
        assert_eq!(find(&["see https://example.com and https://zoom.us/j/9"]).unwrap().url, "https://zoom.us/j/9");
    }
}
