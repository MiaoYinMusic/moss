//! The same window before and after installation.

use gpui::{
    App, Context, Div, FocusHandle, FontStyle, FontWeight, Global, HighlightStyle, InteractiveText,
    KeyDownEvent, LineFragment, Pixels, Render, ScrollHandle, Size, StyledText, TitlebarOptions,
    Window, WindowOptions, div, prelude::*, px, size,
};
use moss_ui_kit::words::Text;

use super::notes::{self, Block, Kind};
use super::{Updates, Version};
use crate::commands::as_mac;
use crate::interface_size::{self, of};
use crate::{application, widgets, widgets::theme};

const WIDTH: f32 = 560.;
pub const MIN_SIZE: Size<Pixels> = size(px(340.), px(160.));
const BODY: f32 = 13.;
const HEADING: f32 = 15.;
const MONO: &str = if cfg!(target_os = "macos") {
    "Menlo"
} else if cfg!(windows) {
    "Consolas"
} else {
    "monospace"
};

#[derive(Default)]
struct Opening {
    busy: bool,
    next: Option<Request>,
}

enum Request {
    Open(Option<Version>, Vec<Block>),
    RefreshOffer,
}

impl Global for Opening {}

pub(crate) struct NotesWindow {
    pub title: String,
    pub(super) blocks: Vec<Block>,
    offer: Option<Version>,
    focus: FocusHandle,
    pub scroll: ScrollHandle,
    rail: widgets::Rail,
    #[cfg(feature = "drive")]
    _answer: Option<gpui::Task<()>>,
}

pub fn show_offer(version: Version, markdown: &str, cx: &mut App) {
    open(Some(version), notes::parse(markdown), cx);
}

fn handle(cx: &App) -> Option<gpui::WindowHandle<NotesWindow>> {
    cx.windows().iter().find_map(|w| w.downcast())
}

pub(super) fn refresh_offer(cx: &mut App) {
    let ready = super::ready(cx);
    let opening = cx.default_global::<Opening>();
    if opening.busy {
        match opening.next {
            Some(Request::Open(None, _)) => return,
            Some(Request::Open(Some(_), _)) if ready.is_some() => {
                return super::offer(cx);
            }
            _ => opening.next = Some(Request::RefreshOffer),
        }
        return;
    }
    let Some(handle) = handle(cx) else { return };
    let replace = handle.update(cx, |view, window, _| {
        if view.offer.is_none() {
            return false;
        }
        if ready.is_none() {
            window.remove_window();
            return false;
        }
        true
    });
    if replace.unwrap_or(false) {
        super::offer(cx);
    }
}

pub(super) fn open(offer: Option<Version>, mut blocks: Vec<Block>, cx: &mut App) {
    let opening = cx.default_global::<Opening>();
    if opening.busy {
        opening.next = Some(Request::Open(offer, blocks));
        return;
    }
    if blocks.is_empty() {
        blocks = notes::parse(t!("No release notes are available for this version."));
    }
    if let Some(handle) = handle(cx) {
        let same = handle.update(cx, |view, window, _| {
            if view.offer == offer && view.blocks == blocks {
                window.activate_window();
                true
            } else {
                window.remove_window();
                false
            }
        });
        if same.unwrap_or(false) {
            return;
        }
    }
    cx.global_mut::<Opening>().busy = true;
    let title = match offer {
        Some(version) => t!("Moss {version} is ready.", version),
        None => t!("What's New in Moss {version}", version = Version::current()),
    };
    let bounds = size(px(WIDTH), height(&blocks, cx));
    let options = WindowOptions {
        window_bounds: Some(interface_size::centered(bounds, cx)),
        window_min_size: Some(MIN_SIZE),
        titlebar: Some(TitlebarOptions {
            title: Some(title.clone().into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let opening = cx.open_window(options, move |window, cx| {
        crate::macos::colour_title_bar(window, theme::window());
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        cx.new(|_cx: &mut Context<NotesWindow>| NotesWindow {
            title,
            blocks,
            offer,
            focus,
            scroll: ScrollHandle::new(),
            rail: Default::default(),
            #[cfg(feature = "drive")]
            _answer: crate::drive::panel_answer_if(_cx, move |name| {
                if offer.is_some() {
                    matches!(name, "Restart Now" | "When I Quit")
                } else {
                    name == "OK"
                }
            })
            .map(|answer| {
                _cx.spawn_in(window, async move |view, cx| {
                    let name = answer.await;
                    let _ = view.update_in(cx, |view, window, cx| view.answer(&name, window, cx));
                })
            }),
        })
    });
    cx.spawn(async move |cx| {
        let result = opening.await;
        cx.update(|cx| {
            let opening = cx.global_mut::<Opening>();
            opening.busy = false;
            match opening.next.take() {
                Some(Request::Open(offer, blocks)) => open(offer, blocks, cx),
                Some(Request::RefreshOffer) => refresh_offer(cx),
                None => {}
            }
        });
        if let Err(error) = result {
            eprintln!("Could not open the release notes. {error}");
        }
    })
    .detach();
}

fn height(blocks: &[Block], cx: &App) -> gpui::Pixels {
    let limit = cx
        .primary_display()
        .map_or(px(600.), |d| of(cx).to_moss(d.bounds().size.height) * 0.7);
    // Title, buttons and the padding above and below the notes.
    let mut height = px(144.);
    for block in blocks {
        let font_size = if block.kind == Kind::Heading {
            HEADING
        } else {
            BODY
        };
        let mut wrapper = cx
            .text_system()
            .line_wrapper(widgets::font(), px(font_size));
        let text: String = block.spans.iter().map(|s| s.text.as_str()).collect();
        let width = px(WIDTH - 48. - indent(block));
        height += px(spacing(block));
        for line in text.split('\n') {
            let fragments = [LineFragment::text(line)];
            let wraps = wrapper
                .wrap_line(&fragments, width, Default::default())
                .count();
            height += px(21.) * (wraps + 1) as f32;
            if height >= limit {
                return limit;
            }
        }
    }
    height.min(limit)
}

fn spacing(block: &Block) -> f32 {
    match block.kind {
        Kind::Heading => 16.,
        Kind::Item { .. } => 6.,
        _ => 10.,
    }
}

fn indent(block: &Block) -> f32 {
    match block.kind {
        Kind::Item { nested: true, .. } => 48.,
        Kind::Item { .. } => 24.,
        _ => 0.,
    }
}

fn row(index: usize, block: &Block) -> Div {
    let mut text = String::new();
    let mut highlights = Vec::new();
    let mut fonts = Vec::new();
    let mut links = Vec::new();
    let mut urls = Vec::new();
    for span in &block.spans {
        let start = text.len();
        text.push_str(&span.text);
        let range = start..text.len();
        let mut style = HighlightStyle {
            font_weight: span.bold.then_some(FontWeight::BOLD),
            font_style: span.italic.then_some(FontStyle::Italic),
            ..Default::default()
        };
        if span.code {
            fonts.push((range.clone(), MONO.into()));
            style.background_color = Some(theme::lane());
        }
        if let Some(url) = &span.link
            && (url.starts_with("https://") || url.starts_with("http://"))
        {
            style.color = Some(theme::accent());
            links.push(range.clone());
            urls.push(url.clone());
        }
        highlights.push((range, style));
    }
    let text = StyledText::new(text)
        .with_highlights(highlights)
        .with_font_family_overrides(fonts);
    let mut row = div()
        .debug_selector(move || format!("note-{index}"))
        .flex()
        .w_full()
        .mt(px(spacing(block)))
        .line_height(px(21.));
    match &block.kind {
        Kind::Heading => row = row.font_weight(FontWeight::BOLD).text_size(px(HEADING)),
        Kind::Item { marker, .. } => {
            row = row.child(
                div()
                    .flex_none()
                    .w(px(indent(block)))
                    .pr_2()
                    .text_right()
                    .text_color(theme::text_dim())
                    .child(marker.clone()),
            );
        }
        _ => {}
    }
    row.child(
        div().flex_1().min_w_0().child(
            InteractiveText::new(("note", index), text)
                .on_click(links, move |i, _, cx| cx.open_url(&urls[i])),
        ),
    )
}

impl NotesWindow {
    fn default_button(&self) -> Text {
        if self.offer.is_some() {
            n!("Restart Now")
        } else {
            n!("OK")
        }
    }

    /// By the English name of the button.
    fn answer(&self, name: &str, window: &mut Window, cx: &mut App) {
        window.remove_window();
        if self.offer.is_some() && self.offer == super::ready(cx) {
            match name {
                "Restart Now" => cx.defer(application::update),
                "When I Quit" => cx.global_mut::<Updates>().is_wanted = true,
                _ => {}
            }
        }
    }
}

impl Render for NotesWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let default = self.default_button();
        let later = n!("When I Quit");
        div()
            .track_focus(&self.focus)
            .map(widgets::without_menu_key)
            .capture_key_down(cx.listener(move |view, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "enter" | "escape" if widgets::is_held(event, cx) => {}
                    "enter" => view.answer(default.0, window, cx),
                    "escape" => window.remove_window(),
                    "w" if as_mac(event.keystroke.modifiers).platform => window.remove_window(),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::window())
            .font(widgets::font())
            .text_color(theme::text())
            .text_size(px(BODY))
            .child(
                div()
                    .flex_none()
                    .px_6()
                    .py_4()
                    .text_size(px(17.))
                    .font_weight(FontWeight::BOLD)
                    .child(widgets::text("notes-title", self.title.clone())),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("notes")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .bg(theme::panel())
                            .px_6()
                            .pt_1()
                            .pb_4()
                            .children(
                                self.blocks
                                    .iter()
                                    .enumerate()
                                    .map(|(i, block)| row(i, block)),
                            ),
                    )
                    // The last three points belong to macOS, which resizes the window there.
                    .child(self.rail.draw(&self.scroll).right(px(4.0))),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .px_6()
                    .py_4()
                    .when(self.offer.is_some(), |bar| {
                        bar.child(widgets::button("later", later.look_up()).on_click(
                            cx.listener(move |view, _, window, cx| {
                                view.answer(later.0, window, cx)
                            }),
                        ))
                    })
                    .child(widgets::primary("accept", default.look_up()).on_click(
                        cx.listener(move |view, _, window, cx| view.answer(default.0, window, cx)),
                    )),
            )
    }
}
