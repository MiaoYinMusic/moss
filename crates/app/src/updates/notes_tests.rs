use super::notes::{Block, Kind, Span, parse};

fn plain(text: &str) -> Span {
    Span {
        text: text.into(),
        ..Span::default()
    }
}

fn bold(text: &str) -> Span {
    Span {
        bold: true,
        ..plain(text)
    }
}

fn paragraph(spans: Vec<Span>) -> Block {
    Block {
        kind: Kind::Paragraph,
        spans,
    }
}

fn heading(text: &str) -> Block {
    Block {
        kind: Kind::Heading,
        spans: vec![bold(text)],
    }
}

fn bullet(spans: Vec<Span>) -> Block {
    Block {
        kind: Kind::Item {
            marker: "•".into(),
            nested: false,
        },
        spans,
    }
}

#[test]
fn every_block_and_span_of_0_2_7() {
    let notes = include_str!("../../../../scripts/ui-tests/notes-027.md");
    assert_eq!(
        parse(notes),
        vec![
            paragraph(vec![plain(
                "Talk to each other in a shared project, and cut, map and shape samples in the Sampler."
            )]),
            bullet(vec![
                bold("Calls:"),
                plain(" click the microphone beside "),
                bold("Play together"),
                plain(". Wear headphones. Everybody needs 0.2.7, and so does the sharing server.")
            ]),
            bullet(vec![
                bold("Sampler:"),
                plain(
                    " trim, zoom, and cut a loop into slices with their own keys. Drag the envelopes as curves, in the Synth too."
                )
            ]),
            bullet(vec![
                bold("Drag preview:"),
                plain(" a dragged file shows where it lands and how long it is.")
            ]),
            bullet(vec![
                bold("Plug-ins:"),
                plain(" Moss loads CLAP, and agents can write native plug-ins.")
            ]),
            paragraph(vec![plain(
                "Moss 0.2.6 and 0.2.7 can work on a project together until it gets a CLAP plug-in."
            )]),
            heading("Calls"),
            bullet(vec![plain(
                "The microphone is off until you click it. Recordings, meters and bounces contain nothing of a call."
            )]),
            bullet(vec![plain(
                "The server stores no speech. There is no end-to-end encryption, so its owner could listen."
            )]),
            bullet(vec![plain(
                "This is the first version with calls. Please tell us how they sound with your microphone and headset."
            )]),
            heading("Sampler and Synth"),
            bullet(vec![plain(
                "Every sample that you drop gets its own key, and pressing it plays only that one. Start and End cannot cross any more."
            )]),
            bullet(vec![plain(
                "Slices come from transients, beats, equal parts or your own cuts, and each goes to a key."
            )]),
            bullet(vec![plain(
                "Classic, One Shot and Slice are tabs above the waveform."
            )]),
            heading("Plug-ins"),
            bullet(vec![plain(
                "Update everybody before you add a CLAP plug-in to a shared project. Older copies of Moss stop receiving changes then, say so, and go on after their update."
            )]),
            bullet(vec![plain(
                "Moss asks you before it adds a plug-in that an agent has written, and checks it in a separate process first."
            )]),
            heading("More"),
            bullet(vec![plain(
                "The keyboard of the Piano Roll shows the keys that you hold."
            )]),
            bullet(vec![plain(
                "Space and the other key commands work again right after you type in a field."
            )]),
            bullet(vec![plain(
                "A region with a missing or damaged recording is no longer silent after you convert it to the Sampler. Moss keeps it and names the recording."
            )]),
            paragraph(vec![
                plain("The "),
                Span {
                    link: Some("https://github.com/MiaoYinMusic/moss/tree/main/docs".into()),
                    ..plain("guides")
                },
                plain(" are sorted anew, in English and Chinese.")
            ]),
        ]
    );
}

#[test]
fn lists_keep_names_formulas_chinese_and_nested_styles() {
    let notes = "## Changes ##\r\n<!-- a\ncomment -->\n* __Open__ `moss_server`\n  + _Try_ <b>my_file_1.wav</b>\n1. [*说明*](https://example.org) a*b*c and 2 * 3 * 4\n  2. 更新";
    assert_eq!(
        parse(notes),
        vec![
            Block {
                kind: Kind::Heading,
                spans: vec![plain("Changes")]
            },
            bullet(vec![
                bold("Open"),
                plain(" "),
                Span {
                    code: true,
                    ..plain("moss_server")
                }
            ]),
            Block {
                kind: Kind::Item {
                    marker: "•".into(),
                    nested: true
                },
                spans: vec![
                    Span {
                        italic: true,
                        ..plain("Try")
                    },
                    plain(" my_file_1.wav")
                ]
            },
            Block {
                kind: Kind::Item {
                    marker: "1.".into(),
                    nested: false
                },
                spans: vec![
                    Span {
                        italic: true,
                        link: Some("https://example.org".into()),
                        ..plain("说明")
                    },
                    plain(" a*b*c and 2 * 3 * 4")
                ]
            },
            Block {
                kind: Kind::Item {
                    marker: "2.".into(),
                    nested: true
                },
                spans: vec![plain("更新")]
            },
        ]
    );
}

#[test]
fn code_preserves_indentation_and_unknown_markup_stays_visible() {
    let code = "  **literal**\n<a> & b";
    assert_eq!(
        parse(&format!("```rust\n{code}\n```")),
        [Block {
            kind: Kind::Code,
            spans: vec![Span {
                code: true,
                ..plain(code)
            }]
        }]
    );
    for line in [
        "#### Text",
        "~~strike~~",
        "![cover](album.png)",
        "***unknown***",
        "[missing](url",
        "**open",
        "a < b > c",
        "---",
        "```rust",
        "更新 _结束",
        "calc_1*2.wav",
    ] {
        assert_eq!(parse(line), [paragraph(vec![plain(line)])]);
    }
}

#[test]
fn a_soft_break_continues_the_paragraph_but_a_blank_line_ends_it() {
    assert_eq!(
        parse("One\n*two*\n\n三"),
        [
            paragraph(vec![
                plain("One"),
                plain(" "),
                Span {
                    italic: true,
                    ..plain("two")
                }
            ]),
            paragraph(vec![plain("三")]),
        ]
    );
}
