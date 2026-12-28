//! How messages name the computer that Moss runs on.

/// The word for THIS machine: “Mac”, and “computer” on Linux. With `Title` it is “Computer” there,
/// for a name such as “This Computer only”.
///
/// It is a literal, so that it works in `concat!`, too, and the value `{computer}` of a text:
/// `format!("It is not on this {computer}.", computer = computer!())`. The languages of the window
/// have the text with this value, and a word for it in the context `computer`.
///
/// It names the machine that Moss runs on, nothing else. Where a real Mac is meant, such as the one
/// of somebody who has an Audio Unit, the text keeps the word. Windows still says “Mac”, too.
#[cfg(not(target_os = "linux"))]
#[macro_export]
macro_rules! computer {
    () => {
        "Mac"
    };
    (Title) => {
        "Mac"
    };
}

/// The word for THIS machine, see above.
#[cfg(target_os = "linux")]
#[macro_export]
macro_rules! computer {
    () => {
        "computer"
    };
    (Title) => {
        "Computer"
    };
}

/// How messages write the key of Capture Recording, as the menu does.
pub(crate) const CAPTURE_KEY: &str = if cfg!(target_os = "linux") {
    "Shift+R"
} else {
    "⇧R"
};

#[cfg(test)]
mod tests {
    #[test]
    fn only_linux_calls_this_machine_a_computer() {
        let words = [
            concat!("on this ", crate::computer!()),
            concat!("This ", crate::computer!(Title), " only"),
        ];
        let expected = match cfg!(target_os = "linux") {
            true => ["on this computer", "This Computer only"],
            false => ["on this Mac", "This Mac only"],
        };
        assert_eq!(words, expected);
    }
}
