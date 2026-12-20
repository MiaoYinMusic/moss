//! How messages name the computer that Moss runs on.

/// The word for THIS machine, as a string literal, so that it works in
/// `concat!` as well as in `format!`.
///
/// - `computer!()`: "Mac" on macOS, "computer" on Linux.
/// - `computer!(Title)`: "Mac" on macOS, "Computer" on Linux.
/// - `computer!(os)`: "macOS" on macOS, "Linux" on Linux.
///
/// It names the machine that Moss runs on, nothing else. Where "Mac" names the
/// platform or a format ("Only on Mac (Audio Unit)", Audio Units), the text
/// keeps the literal word.
#[cfg(target_os = "macos")]
#[macro_export]
macro_rules! computer {
    () => {
        "Mac"
    };
    (Title) => {
        "Mac"
    };
    (os) => {
        "macOS"
    };
}

/// The word for THIS machine, as a string literal, so that it works in
/// `concat!` as well as in `format!`.
///
/// - `computer!()`: "Mac" on macOS, "computer" on Linux.
/// - `computer!(Title)`: "Mac" on macOS, "Computer" on Linux.
/// - `computer!(os)`: "macOS" on macOS, "Linux" on Linux.
///
/// It names the machine that Moss runs on, nothing else. Where "Mac" names the
/// platform or a format ("Only on Mac (Audio Unit)", Audio Units), the text
/// keeps the literal word.
#[cfg(target_os = "linux")]
#[macro_export]
macro_rules! computer {
    () => {
        "computer"
    };
    (Title) => {
        "Computer"
    };
    (os) => {
        "Linux"
    };
}

#[cfg(test)]
mod tests {
    const SENTENCE: &str = concat!("This ", crate::computer!(Title), " only");

    #[cfg(target_os = "macos")]
    #[test]
    fn names_this_machine_mac_on_macos() {
        assert_eq!(crate::computer!(), "Mac");
        assert_eq!(crate::computer!(Title), "Mac");
        assert_eq!(crate::computer!(os), "macOS");
        assert_eq!(SENTENCE, "This Mac only");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn names_this_machine_computer_on_linux() {
        assert_eq!(crate::computer!(), "computer");
        assert_eq!(crate::computer!(Title), "Computer");
        assert_eq!(crate::computer!(os), "Linux");
        assert_eq!(SENTENCE, "This Computer only");
    }
}
