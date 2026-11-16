//! The privacy scrub: what must never leave the machine in free text (a log
//! message, a panic message). See "Privacy rules" in `plans/telemetry.md`.
//!
//! Replaced: IP addresses (v4 with an optional port, v6), e-mail addresses,
//! the user-name segment of home-directory paths, and this machine's user
//! and host names as the environment knows them. Callers add what only they
//! know (a player name, a typed server address) with [`scrub_with`].
//!
//! Structured data never goes through here: metric labels and resource
//! attributes are fixed vocabularies, chosen in code.

/// Stands for a removed IP address.
pub const IP: &str = "<ip>";
/// Stands for a removed e-mail address.
pub const EMAIL: &str = "<email>";
/// Stands for the user-name segment of a home path.
pub const USER: &str = "<user>";
/// Stands for a caller-supplied or environment secret.
pub const REDACTED: &str = "<redacted>";

/// Environment variables holding the user's or the machine's name.
const IDENTITY_VARS: [&str; 5] = ["USERNAME", "USER", "LOGNAME", "COMPUTERNAME", "HOSTNAME"];

/// Shorter values are not replaced: a two-letter user name would eat every
/// word containing those letters.
const MIN_SECRET_CHARS: usize = 3;

/// Path prefixes (ASCII lower case) followed by a user name.
const HOME_MARKERS: [&str; 5] = [
    "\\users\\",
    "/users/",
    "/home/",
    "\\documents and settings\\",
    "/var/home/",
];

/// `text` with every pattern of the module docs replaced.
pub fn scrub(text: &str) -> String {
    scrub_with(text, &[])
}

/// [`scrub`], also replacing every occurrence of each of `secrets`
/// (case-insensitive; blank or very short ones are ignored).
pub fn scrub_with(text: &str, secrets: &[&str]) -> String {
    let env: Vec<String> = IDENTITY_VARS
        .iter()
        .filter_map(|var| std::env::var(var).ok())
        .collect();
    let mut out = text.to_owned();
    for secret in secrets
        .iter()
        .copied()
        .chain(env.iter().map(String::as_str))
    {
        out = replace_ignore_case(&out, secret.trim(), REDACTED);
    }
    let out = home_paths(&out);
    let out = emails(&out);
    let out = ipv4(&out);
    ipv6(&out)
}

/// Whether [`scrub`] would change `text`.
pub fn needs_scrub(text: &str) -> bool {
    scrub(text) != text
}

fn replace_ignore_case(text: &str, needle: &str, with: &str) -> String {
    if needle.chars().count() < MIN_SECRET_CHARS {
        return text.to_owned();
    }
    let hay = text.to_lowercase();
    let needle = needle.to_lowercase();
    // `to_lowercase` may change byte lengths outside ASCII; fall back to an
    // exact match then, rather than cut a string at a wrong index.
    if hay.len() != text.len() {
        return text.replace(&needle, with);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = 0;
    while let Some(found) = hay[rest..].find(&needle) {
        let start = rest + found;
        out.push_str(&text[rest..start]);
        out.push_str(with);
        rest = start + needle.len();
    }
    out.push_str(&text[rest..]);
    out
}

fn is_separator(c: char) -> bool {
    matches!(c, '\\' | '/' | '"' | '\'' | '`' | ')' | ']' | '>') || c.is_whitespace()
}

/// `C:\Users\jh\...` -> `C:\Users\<user>\...` (and `/home/`, `/Users/`).
fn home_paths(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut rest = 0;
    loop {
        let next = HOME_MARKERS
            .iter()
            .filter_map(|marker| {
                lower[rest..]
                    .find(marker)
                    .map(|at| (rest + at, marker.len()))
            })
            .min();
        let Some((at, len)) = next else { break };
        let name_start = at + len;
        let name_end = text[name_start..]
            .find(is_separator)
            .map_or(text.len(), |i| name_start + i);
        out.push_str(&text[rest..name_start]);
        if name_end > name_start {
            out.push_str(USER);
        }
        rest = name_end;
    }
    out.push_str(&text[rest..]);
    out
}

fn emails(text: &str) -> String {
    let local = |c: char| c.is_ascii_alphanumeric() || "._%+-".contains(c);
    let domain = |c: char| c.is_ascii_alphanumeric() || ".-".contains(c);
    let mut out = String::with_capacity(text.len());
    let mut rest = 0;
    while let Some(found) = text[rest..].find('@') {
        let at = rest + found;
        let start = text[rest..at]
            .rfind(|c: char| !local(c))
            .map_or(rest, |i| rest + i + 1);
        let end = text[at + 1..]
            .find(|c: char| !domain(c))
            .map_or(text.len(), |i| at + 1 + i);
        let host = text[at + 1..end].trim_end_matches('.');
        let end = at + 1 + host.len();
        let is_email =
            start < at && host.split('.').count() >= 2 && host.split('.').all(|p| !p.is_empty());
        if is_email {
            out.push_str(&text[rest..start]);
            out.push_str(EMAIL);
        } else {
            out.push_str(&text[rest..=at]);
        }
        rest = if is_email { end } else { at + 1 };
    }
    out.push_str(&text[rest..]);
    out
}

/// Length of a dotted quad at the start of `s` (with a `:port`), if any.
fn ipv4_len(s: &[u8]) -> Option<usize> {
    let mut i = 0;
    for octet in 0..4 {
        if octet > 0 {
            if s.get(i) != Some(&b'.') {
                return None;
            }
            i += 1;
        }
        let digits = s[i..].iter().take_while(|b| b.is_ascii_digit()).count();
        if !(1..=3).contains(&digits) {
            return None;
        }
        let value: u32 = std::str::from_utf8(&s[i..i + digits]).ok()?.parse().ok()?;
        if value > 255 {
            return None;
        }
        i += digits;
    }
    // `1.2.3.4.5` is a version, not an address.
    if s.get(i).is_some_and(u8::is_ascii_alphanumeric)
        || (s.get(i) == Some(&b'.') && s.get(i + 1).is_some_and(u8::is_ascii_digit))
    {
        return None;
    }
    if s.get(i) == Some(&b':') {
        let port = s[i + 1..].iter().take_while(|b| b.is_ascii_digit()).count();
        if port > 0 {
            i += 1 + port;
        }
    }
    Some(i)
}

fn ipv4(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut rest = 0;
    let mut i = 0;
    while i < bytes.len() {
        let boundary = i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'.');
        if boundary
            && bytes[i].is_ascii_digit()
            && let Some(len) = ipv4_len(&bytes[i..])
        {
            out.push_str(&text[rest..i]);
            out.push_str(IP);
            i += len;
            rest = i;
            continue;
        }
        i += 1;
    }
    out.push_str(&text[rest..]);
    out
}

/// A run of hex digits and colons that reads as an IPv6 address: a `::`, or
/// eight groups; groups of at most four digits; at least one decimal digit
/// (so `dead::beef`-like Rust paths survive).
fn is_ipv6(run: &str) -> bool {
    let colons = run.matches(':').count();
    (run.contains("::") || colons == 7)
        && colons >= 2
        && run.split(':').all(|group| group.len() <= 4)
        && run.bytes().any(|b| b.is_ascii_digit())
        && !run.contains(":::")
}

fn ipv6(text: &str) -> String {
    let bytes = text.as_bytes();
    let run_byte = |b: u8| b.is_ascii_hexdigit() || b == b':';
    let mut out = String::with_capacity(text.len());
    let mut rest = 0;
    let mut i = 0;
    while i < bytes.len() {
        let boundary = i == 0
            || !(bytes[i - 1].is_ascii_alphanumeric() || matches!(bytes[i - 1], b':' | b'.'));
        if boundary && run_byte(bytes[i]) {
            let len = bytes[i..].iter().take_while(|b| run_byte(**b)).count();
            let after = bytes.get(i + len);
            let ends_clean = after.is_none_or(|b| !b.is_ascii_alphanumeric() && *b != b'.');
            if ends_clean && is_ipv6(&text[i..i + len]) {
                out.push_str(&text[rest..i]);
                out.push_str(IP);
                i += len;
                rest = i;
                continue;
            }
            i += len;
            continue;
        }
        i += 1;
    }
    out.push_str(&text[rest..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ip_addresses_are_removed_with_their_port() {
        assert_eq!(
            scrub("peer 192.168.1.20:5000 timed out"),
            "peer <ip> timed out"
        );
        assert_eq!(scrub("from 10.0.0.1."), "from <ip>.");
        assert_eq!(scrub("v6 [2001:db8::1]:5001 gone"), "v6 [<ip>]:5001 gone");
        assert_eq!(scrub("loopback ::1 ok"), "loopback <ip> ok");
        assert_eq!(scrub("full fe80:0:0:0:202:b3ff:fe1e:8329"), "full <ip>");
    }

    #[test]
    fn code_locations_versions_and_paths_survive() {
        for kept in [
            "panicked at crates/server/src/game.rs:12:5",
            "bevy 0.19.0 and lightyear 1.2.3.4.5",
            "999.1.1.1 is no address",
            "std::io::Error and dead::beef",
            "tick 12:30:45",
        ] {
            assert_eq!(scrub(kept), kept, "{kept}");
        }
    }

    #[test]
    fn home_paths_lose_the_user_name() {
        assert_eq!(
            scrub(r"at C:\Users\Flynn\code\main.rs:3"),
            r"at C:\Users\<user>\code\main.rs:3"
        );
        assert_eq!(scrub("/home/flynn/.cargo/x"), "/home/<user>/.cargo/x");
        assert_eq!(scrub("/Users/flynn"), "/Users/<user>");
    }

    #[test]
    fn emails_and_caller_secrets_are_removed() {
        assert_eq!(scrub("mail flynn@encom.com now"), "mail <email> now");
        assert_eq!(scrub("not@an address"), "not@an address");
        assert_eq!(
            scrub_with("Kevin joined from Grid", &["kevin", "grid", "x"]),
            "<redacted> joined from <redacted>"
        );
    }

    #[test]
    fn needs_scrub_flags_only_changed_text() {
        assert!(needs_scrub("addr 1.2.3.4"));
        assert!(!needs_scrub("Turn rejected"));
    }
}
