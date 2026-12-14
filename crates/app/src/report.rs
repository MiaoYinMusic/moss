//! Moss > Report a Problem: a new issue on GitHub, filled in as far as Moss can.

use std::process::Command;

use gpui::App;

use crate::updates::{RELEASE, REPOSITORY, Version};

/// GitHub offers the same one to those who begin there.
const TEMPLATE: &str = include_str!("../../../.github/ISSUE_TEMPLATE/problem.md");

pub fn open(cx: &App) {
    cx.open_url(&address(&about()));
}

/// What has to be known about this Moss and this Mac. `moss --version` prints it.
pub fn about() -> String {
    let system = Command::new("/usr/sbin/sysctl")
        .args(["-n", "kern.osproductversion", "machdep.cpu.brand_string"])
        .output();
    let system = match &system {
        Ok(output) => String::from_utf8_lossy(&output.stdout),
        Err(_) => "unknown".into(),
    };
    let system: Vec<_> = system.lines().collect();
    format!(
        "Moss {} ({})\nmacOS {}",
        Version::current(),
        RELEASE.unwrap_or("built from source"),
        system.join(", ")
    )
}

fn address(about: &str) -> String {
    let body = filled_in(about);
    format!(
        "https://github.com/{REPOSITORY}/issues/new?labels=bug&body={}",
        encode(&body)
    )
}

/// The template without its header, and with `about` instead of the comment.
fn filled_in(about: &str) -> String {
    let body = TEMPLATE.splitn(3, "---\n").nth(2).unwrap_or(TEMPLATE);
    let body = match body.split_once("<!--") {
        Some((questions, _)) => questions,
        None => body,
    };
    format!("{}\n\n{about}\n", body.trim())
}

/// For the query of an address.
fn encode(text: &str) -> String {
    let mut encoded = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                encoded.push(byte.into());
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_asks_the_questions_and_says_where_it_happened() {
        let report = filled_in("Moss 1.2.3 (abc)\nmacOS 14.1, Apple M1");
        assert!(report.starts_with("**What happened?**"), "{report}");
        assert!(
            report
                .ends_with("**Where did it happen?**\n\nMoss 1.2.3 (abc)\nmacOS 14.1, Apple M1\n")
        );
        assert!(!report.contains("<!--") && !report.contains("labels:"));
    }

    #[test]
    fn the_address_is_a_single_word() {
        let address = address("A & B = “C”?");
        let (start, body) = address.split_once("&body=").unwrap();
        assert!(start.ends_with("/issues/new?labels=bug"));
        assert!(
            body.ends_with("A%20%26%20B%20%3D%20%E2%80%9CC%E2%80%9D%3F%0A"),
            "{body}"
        );
    }

    #[test]
    fn it_knows_this_mac() {
        let about = about();
        let (moss, mac) = about.split_once('\n').unwrap();
        assert_eq!(
            moss,
            format!("Moss {} (built from source)", Version::current())
        );
        assert!(mac.starts_with("macOS ") && mac.contains(", "), "{mac}");
    }
}
