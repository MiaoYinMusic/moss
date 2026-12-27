//! Moss > Report a Problem: a new issue on GitHub, filled in as far as Moss can.

#[cfg(target_os = "macos")]
use std::process::Command;

use gpui::App;

#[cfg(target_os = "macos")]
use crate::updates::RELEASE;
use crate::updates::{REPOSITORY, Version};

/// GitHub offers the same one to those who begin there.
const TEMPLATE: &str = include_str!("../../../.github/ISSUE_TEMPLATE/problem.md");

pub fn open(cx: &App) {
    cx.open_url(&address(&about()));
}

/// The commit that this Moss was built from, when its builder said so.
#[cfg(not(target_os = "macos"))]
const COMMIT: Option<&str> = option_env!("MOSS_COMMIT");

/// What has to be known about this Moss and this Mac. `moss --version` prints it.
#[cfg(target_os = "macos")]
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

/// What has to be known about this Moss and this computer. `moss --version` prints it.
#[cfg(target_os = "linux")]
pub fn about() -> String {
    let os_release = std::fs::read_to_string("/etc/os-release").ok();
    linux_about(&Version::current(), COMMIT, os_release.as_deref())
}

/// What has to be known about this Moss and this computer. `moss --version` prints it.
#[cfg(windows)]
pub fn about() -> String {
    use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
    use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;
    let mut system = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: the pointer is to a local that says how large it is. It cannot fail.
    unsafe { RtlGetVersion(&mut system) };
    format!(
        "Moss {} ({})\nWindows {}.{}.{}",
        Version::current(),
        COMMIT.unwrap_or("unknown"),
        system.dwMajorVersion,
        system.dwMinorVersion,
        system.dwBuildNumber
    )
}

#[cfg(target_os = "linux")]
fn linux_about(version: &Version, commit: Option<&str>, os_release: Option<&str>) -> String {
    let system = os_release.and_then(pretty_name).unwrap_or("Linux");
    format!("Moss {version} ({})\n{system}", commit.unwrap_or("unknown"))
}

/// `PRETTY_NAME` of os-release, without the quotes around it.
#[cfg(target_os = "linux")]
fn pretty_name(os_release: &str) -> Option<&str> {
    let value = os_release
        .lines()
        .find_map(|line| line.trim().strip_prefix("PRETTY_NAME="))?;
    let value = ['"', '\'']
        .iter()
        .find_map(|quote| value.strip_prefix(*quote)?.strip_suffix(*quote))
        .unwrap_or(value)
        .trim();
    (!value.is_empty()).then_some(value)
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

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_names_the_commit_it_was_built_from_or_unknown() {
        let version = Version::parse("1.2.3").unwrap();
        let os_release = "NAME=\"Ubuntu\"\nPRETTY_NAME=\"Ubuntu 24.04.3 LTS\"\nID=ubuntu\n";

        let built = linux_about(&version, Some("abc1234"), Some(os_release));
        let unknown = linux_about(&version, None, Some(os_release));

        assert_eq!(built, "Moss 1.2.3 (abc1234)\nUbuntu 24.04.3 LTS");
        assert_eq!(unknown, "Moss 1.2.3 (unknown)\nUbuntu 24.04.3 LTS");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_reads_the_pretty_name_however_it_is_quoted() {
        let version = Version::parse("1.2.3").unwrap();
        let system = |os_release| {
            let about = linux_about(&version, None, Some(os_release));
            about.split_once('\n').unwrap().1.to_owned()
        };

        assert_eq!(system("PRETTY_NAME=\"Fedora Linux 41\""), "Fedora Linux 41");
        assert_eq!(system("PRETTY_NAME='Arch Linux'"), "Arch Linux");
        assert_eq!(system("ID=debian\nPRETTY_NAME=Debian"), "Debian");
        assert_eq!(system("ID=debian\nPRETTY_NAME=\"\""), "Linux");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_without_os_release_is_just_linux() {
        let version = Version::parse("1.2.3").unwrap();

        let about = linux_about(&version, Some("abc1234"), None);

        assert_eq!(about, "Moss 1.2.3 (abc1234)\nLinux");
    }

    #[cfg(target_os = "macos")]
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
