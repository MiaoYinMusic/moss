//! How messages name the computer that Moss runs on.

/// The word for this machine: “Mac”, and “computer” elsewhere.
/// With `Title` it is “Computer” for a name such as “This Computer only”.
///
/// It is a literal, so that it works in `concat!`, too, and the value `{computer}` of a text:
/// `format!("It is not on this {computer}.", computer = computer!())`. The languages of the window
/// have the text with this value, and a word for it in the context `computer`.
///
/// It names the machine that Moss runs on, nothing else. Where a real Mac is meant, such as the one
/// of somebody who has an Audio Unit, the text keeps the word.
#[cfg(target_os = "macos")]
#[macro_export]
macro_rules! computer {
    () => {
        "Mac"
    };
    (Title) => {
        "Mac"
    };
}

/// The word for this machine, see above.
#[cfg(not(target_os = "macos"))]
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
pub(crate) const CAPTURE_KEY: &str = if cfg!(target_os = "macos") {
    "⇧R"
} else {
    "Shift+R"
};

#[cfg(test)]
mod tests {
    #[test]
    fn the_words_name_the_computer_running_moss() {
        let words = [
            concat!("on this ", crate::computer!()),
            concat!("This ", crate::computer!(Title), " only"),
        ];
        let expected = if cfg!(target_os = "macos") {
            ["on this Mac", "This Mac only"]
        } else {
            ["on this computer", "This Computer only"]
        };
        assert_eq!(words, expected);
    }
}
