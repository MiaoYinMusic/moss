use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{
    ClickEvent, Div, FontWeight, HighlightStyle, Render, Stateful, StyledText, canvas, div, px,
    uniform_list,
};
use moss_project_model::SAMPLE_RATE;
use moss_project_session::{FileState, Instrument};
use moss_ui_kit::words;

use super::*;
use crate::commands::{ImportAudio, PlayProjectAudio, hint, written};
use crate::project_window::history_panel::file_time;
use crate::project_window::layout::BARS_HEIGHT;
use crate::project_window::workspace::person_colour;
use crate::timeline::files::MovingFile;
use crate::widgets::icons::{Icon, icon};
use crate::{widgets, widgets::theme};

const HEADER: f32 = 117.;
pub(super) const LINE: f32 = 52.;
const DETAIL: f32 = 219.;
const DIMMED: f32 = 0.4;
const NO_AUDIO: Text = n!("No audio in this song yet.");

fn horizontal() -> Div {
    div().flex().items_center().min_w_0()
}

fn dim() -> Div {
    div().text_size(px(11.)).text_color(theme::text_dim())
}

fn title() -> Div {
    div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD)
}

fn length(frames: u64) -> String {
    let seconds = (frames as f64 / SAMPLE_RATE).round() as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn date(row: &Row, full: bool) -> String {
    file_time(
        UNIX_EPOCH + Duration::from_millis(row.audio.made.unix_ms()),
        (!full).then(SystemTime::now),
    )
}

fn badge(row: &Row, w: &Workspace, size: f32) -> Div {
    let author = row.audio.author;
    let colour = w
        .colour_of(author)
        .unwrap_or_else(|| person_colour(w.project(), author, None));
    let initial = row
        .who
        .chars()
        .next()
        .unwrap_or('?')
        .to_uppercase()
        .to_string();
    horizontal()
        .flex_none()
        .justify_center()
        .size(px(size))
        .rounded_full()
        .bg(colour)
        .text_color(theme::on(colour))
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(10.))
        .child(initial)
}

fn is_playable(w: &Workspace, file: FileHash) -> bool {
    !matches!(
        w.file_state(file),
        FileState::Damaged
            | FileState::Unsupported(_)
            | FileState::Missing
            | FileState::Downloading(_)
    )
}

/// A name that is probably cut off shows whole under the pointer.
fn whole_name(name: Stateful<Div>, text: &str) -> Stateful<Div> {
    name.when(text.chars().count() > 24, |d| {
        d.tooltip(widgets::tip(text.to_owned()))
    })
}

/// Where the words are in a name.
fn found(name: &str, query: &str) -> Vec<Range<usize>> {
    let lower = name.to_lowercase();
    let mut matches: Vec<_> = query
        .to_lowercase()
        .split_whitespace()
        .flat_map(|word| lower.match_indices(word).map(|(i, word)| i..i + word.len()))
        // In small letters a name can be longer, and all that follows moves.
        .filter(|range| {
            let there = name.get(range.clone()).map(str::to_lowercase);
            there.as_deref() == Some(&lower[range.clone()])
        })
        .collect();
    matches.sort_by_key(|r| r.start);
    matches
}

fn highlighted(name: &str, query: &str, selected: bool) -> StyledText {
    let mut end = 0;
    let mut highlights = Vec::new();
    for range in found(name, query) {
        if range.start < end {
            continue;
        }
        end = range.end;
        let style = HighlightStyle {
            background_color: Some(if selected {
                theme::lcd()
            } else {
                theme::accent_soft()
            }),
            ..Default::default()
        };
        highlights.push((range, style));
    }
    StyledText::new(name.to_owned()).with_highlights(highlights)
}

fn facts(w: &Workspace, file: FileHash) -> String {
    let Some(overview) = w.session().file_overview(file) else {
        return match w.file_state(file) {
            FileState::Damaged => t!("Damaged"),
            FileState::Unsupported(_) => t!("Can't be read yet"),
            FileState::Missing if !w.is_with_others(file) => t!("Missing"),
            _ => "",
        }
        .into();
    };
    let f = overview.facts;
    let bits = f
        .bits
        .map(|n| format!(" · {}", t!("{n}-bit", n)))
        .unwrap_or_default();
    let channels = match f.channels {
        1 => t!("Mono").to_owned(),
        2 => t!("Stereo").to_owned(),
        n => t!("{n} channels", n),
    };
    let mb = f.bytes as f64 / 1_000_000.;
    format!(
        "{} · {} kHz{bits} · {channels} · {mb:.1} MB",
        // “Audio”, if Moss does not know the kind.
        words::text("", f.kind),
        f.sample_rate / 1000.
    )
}

impl AudioPanel {
    fn import(&self, button: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        button
            .tooltip(widgets::tip(hint::<ImportAudio>()))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(Request::Import)))
    }

    fn empty(&self, cx: &Context<Self>) -> Div {
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .child(icon(Icon::Wave, 32., theme::text_dim()))
            .child(
                widgets::text("files-empty", NO_AUDIO.look_up())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(16.)),
            )
            .child(
                div()
                    .text_color(theme::text_dim())
                    .child(t!("Record on an audio track, or drag audio files here.")),
            )
            .child(self.import(
                widgets::button("files-import", t!("Import Audio File…")),
                cx,
            ))
    }

    /// What stands in the list instead of rows, and its id.
    pub(crate) fn nothing(&self, cx: &App) -> (&'static str, String) {
        let query = self.search.read(cx).text();
        if !query.is_empty() {
            let text = match self.unused {
                true => t!("No unused audio matches “{query}”", query),
                false => t!("No audio matches “{query}”", query),
            };
            ("files-none", text)
        } else if self.rows.is_empty() {
            ("files-empty", NO_AUDIO.look_up().into())
        } else {
            ("files-none", t!("No unused audio files.").into())
        }
    }

    fn sort(&self, cx: &Context<Self>) -> Div {
        let current = Order::ALL
            .iter()
            .position(|&(o, _)| o == self.order)
            .unwrap();
        let button = widgets::menu_button(
            "files-sort",
            Order::ALL[current].1.look_up(),
            self.menu.is_some(),
        )
        .w_full()
        .justify_between()
        .bg(theme::control())
        .h(px(26.))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.focus.focus(window, cx);
            this.menu = this.menu.is_none().then(|| MenuKeys::at(current));
            cx.notify();
        }));
        div()
            .relative()
            .w(px(126.))
            .flex_none()
            .child(button)
            .when_some(self.menu.as_ref(), |d, menu| {
                let rows = Order::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(i, (order, name))| {
                        let row = widgets::menu_row(
                            format!("files-{}", name.0),
                            name.look_up(),
                            order == self.order,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.sort_by(order, cx)));
                        menu.line(i, row)
                    });
                d.child(widgets::menu_below(
                    rows,
                    cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        cx.notify();
                    }),
                ))
            })
    }

    fn header(&self, cx: &Context<Self>) -> Div {
        let query = self.search.read(cx).text();
        let tabs = [("files-all", t!("All")), ("files-unused", t!("Unused"))];
        let filter = horizontal()
            .flex_1()
            .rounded_md()
            .bg(theme::lcd())
            .p(px(2.))
            .gap(px(2.))
            .children(tabs.into_iter().enumerate().map(|(i, (id, label))| {
                let selected = self.unused == (i == 1);
                widgets::toggle_in(
                    theme::lit(),
                    id,
                    format!("{label}  {}", self.counts[i]),
                    selected,
                )
                .flex_1()
                .px_1()
                .text_size(px(12.))
                .when(!selected, |d| d.bg(theme::lcd()))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.unused = i == 1;
                    this.filter(cx);
                    this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                }))
            }));
        let plus =
            widgets::icon_button("files-import", t!("Import Audio File…"), Icon::Plus, false)
                .bg(theme::control())
                .h(px(28.));
        div()
            .flex_none()
            .h(px(HEADER))
            .px_3()
            .border_b_1()
            .border_color(theme::border())
            .child(
                horizontal()
                    .h(px(42.))
                    .gap_2()
                    .child(title().child(t!("Project Audio")))
                    .child(dim().flex_1().when(!query.is_empty(), |d| {
                        d.child(t!(
                            self.rows.len(),
                            "{found} of {n} file" | "{found} of {n} files",
                            found = self.filtered.len()
                        ))
                    }))
                    .child(self.import(plus, cx)),
            )
            .child(
                horizontal()
                    .key_context("AudioSearch")
                    .gap_1()
                    .child(div().flex_1().min_w_0().child(self.search.clone()))
                    .when(!query.is_empty(), |d| {
                        d.child(widgets::close("files-clear").on_click(cx.listener(
                            |this, _, window, cx| {
                                this.search.update(cx, |field, cx| {
                                    field.set_value(String::new(), false, cx)
                                });
                                this.focus.focus(window, cx);
                            },
                        )))
                    }),
            )
            .child(
                horizontal()
                    .gap_2()
                    .mt_2()
                    .child(filter)
                    .child(self.sort(cx)),
            )
    }

    fn play_button(
        &self,
        id: String,
        file: FileHash,
        take: Option<Range<u64>>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let active = self.listening.is_some_and(|p| {
            p.file == file
                && take
                    .as_ref()
                    .is_none_or(|range| p.frame.is_some_and(|at| range.contains(&at)))
        });
        let large = id == "file-play";
        let (shape, label) = match (active, &take) {
            (true, _) => (Icon::Stop, t!("Stop")),
            (false, None) => (Icon::Play, t!("Play")),
            (false, Some(_)) => (Icon::Play, t!("Play from Here to the End")),
        };
        let from = if active {
            None
        } else {
            take.map(|range| range.start)
        };
        widgets::icon_button(id, label, shape, false)
            .size(px(if large { 30. } else { 20. }))
            .rounded_full()
            .bg(if active {
                theme::accent()
            } else {
                theme::control()
            })
            .tooltip(widgets::tip(if large {
                hint::<PlayProjectAudio>()
            } else {
                label.into()
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.focus.focus(window, cx);
                this.select(Some(file), cx);
                cx.emit(Request::Play(file, from));
            }))
    }

    fn file_name(&self, index: usize, selected: bool, cx: &Context<Self>) -> Div {
        let row = self.row(index);
        let audio = &row.audio;
        let query = self.search.read(cx).text();
        div()
            .flex_1()
            .min_w_0()
            .ml(px(6.))
            .child(whole_name(
                div().id(("file-name", index)).truncate().child(highlighted(
                    &audio.name,
                    query,
                    selected,
                )),
                &audio.name,
            ))
            .child(
                horizontal()
                    .h(px(19.))
                    .gap_1()
                    .child(badge(row, self.document.read(cx), 15.))
                    .child(
                        dim()
                            .min_w_0()
                            .truncate()
                            .child(highlighted(&row.who, query, selected)),
                    )
                    .child(dim().flex_none().child(format!("· {}", date(row, false)))),
            )
    }

    fn status(&self, index: usize, duration: u64, w: &Workspace) -> Div {
        let audio = &self.row(index).audio;
        let file = audio.file;
        let problem = match w.file_state(file) {
            FileState::Damaged => Some(t!("Damaged")),
            FileState::Unsupported(_) => Some(t!("Can't be read yet")),
            FileState::Missing if !w.is_with_others(file) => Some(t!("Missing")),
            _ => None,
        };
        let uses = audio.uses();
        let status = if let Some(problem) = problem {
            problem.to_owned()
        } else if self.unused
            && let Some(overview) = w.session().file_overview(file)
        {
            format!("{:.1} MB", overview.facts.bytes as f64 / 1_000_000.)
        } else {
            match uses {
                // Another alternative needs it.
                0 if audio.is_used() => t!("Not used here").into(),
                0 => t!("Unused").into(),
                n => t!(n, "{n} use" | "{n} uses"),
            }
        };
        dim()
            .flex_none()
            .text_right()
            .ml_1()
            .child(
                div()
                    .debug_selector(move || format!("file-{index}-uses-{uses}"))
                    .child(widgets::text("file-uses", status))
                    .when(problem.is_some(), |d| d.text_color(theme::alarm())),
            )
            .child(div().h(px(19.)).child(length(duration)))
    }

    fn file(&self, index: usize, cx: &Context<Self>) -> Div {
        let row = self.row(index);
        let audio = &row.audio;
        let file = audio.file;
        let selected = self.selected == Some(file);
        let expanded = self.expanded.contains(&file);
        let w = self.document.read(cx);
        let frames = w.session().file_frames(file);
        let duration = frames.unwrap_or(audio.frames);
        let playable = is_playable(w, file);
        let triangle = if expanded {
            Icon::TriangleDown
        } else {
            Icon::TriangleRight
        };
        let fold = widgets::icon_button(
            format!("file-fold-{index}"),
            t!("Show uses"),
            triangle,
            false,
        )
        .w(px(20.))
        // A file that is not used here has nothing to show.
        .when(audio.uses() == 0, |d| d.invisible())
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.focus.focus(window, cx);
            this.choose(index, cx);
            this.fold(!expanded, cx);
        }));
        let playing = self.listening.is_some_and(|p| p.file == file);
        let wave = div()
            .relative()
            .flex_none()
            .w(px(84.))
            .h(px(32.))
            .child(self.waves.draw(row, w, 0..duration, 84))
            .when(playable || playing, |d| {
                let play = self.play_button(format!("file-listen-{index}"), file, None, cx);
                d.child(
                    div()
                        .absolute()
                        .top(px(6.))
                        .left_1()
                        .child(play)
                        .when(!selected && !playing, |b| {
                            b.invisible().group_hover("file", |s| s.visible())
                        }),
                )
            });
        let item = horizontal()
            .id(("file", index))
            .group("file")
            .relative()
            .debug_selector(move || format!("file-{index}"))
            .h(px(LINE))
            .pl_2()
            .pr_3()
            .border_b_1()
            .border_color(theme::divider())
            .when(selected, |d| d.bg(theme::accent_soft()))
            .when(!selected, |d| d.hover(|s| s.bg(theme::control_hover())))
            .child(fold)
            .child(wave)
            .child(self.file_name(index, selected, cx))
            .child(self.status(index, duration, w))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus.focus(window, cx);
                this.choose(index, cx);
            }))
            .when_some(frames.filter(|_| playable), |d, frames| {
                let moving = MovingFile {
                    file,
                    name: audio.name.clone(),
                    frames,
                };
                let focus = self.focus.clone();
                d.on_drag(moving, move |file, _, window, cx| {
                    focus.focus(window, cx);
                    cx.new(|_| widgets::Tip(file.name.clone()))
                })
            });
        let item = widgets::findable(item, format!("file-{index}"), audio.name.clone());
        div().h(px(LINE)).child(item)
    }

    fn part(&self, index: usize, j: usize, part: &Part, cx: &Context<Self>) -> Div {
        let row = self.row(index);
        let w = self.document.read(cx);
        let project = w.project();
        let line = horizontal()
            .h(px(LINE / 2.))
            .pl_6()
            .pr_3()
            .gap_2()
            .text_size(px(12.));
        let (track, clip) = match part {
            Part::Heading(label) => {
                return line.child(
                    dim()
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(label.clone()),
                );
            }
            Part::Take(name, range) => {
                let id = format!("file-take-{index}-{j}");
                return line
                    .child(self.play_button(id, row.audio.file, Some(range.clone()), cx))
                    .child(div().w(px(48.)).flex_none().truncate().child(name.clone()))
                    .child(div().flex_1().min_w_0().h(px(20.)).child(self.waves.draw(
                        row,
                        w,
                        range.clone(),
                        218,
                    )))
                    .child(dim().child(length(range.end.saturating_sub(range.start))));
            }
            Part::Region(id) => {
                let Some(c) = project.clip(*id) else {
                    return line;
                };
                (c.track, Some(c))
            }
            Part::Sampler(id) => (*id, None),
        };
        let Some(t) = project.track(track) else {
            return line;
        };
        let id = clip.map(|c| c.id);
        let name = clip
            .map(|c| &c.name)
            .filter(|s| !s.is_empty())
            .unwrap_or(&t.name);
        let label = clip.map_or_else(
            || Instrument::Sampler.name().to_owned(),
            |c| t!("Bar {bar}", bar = project.bars().at(c.start).index + 1),
        );
        let button = line
            .id(gpui::SharedString::from(format!("file-region-{index}-{j}")))
            .relative()
            .debug_selector(move || format!("file-region-{index}-{j}"))
            .hover(|s| s.bg(theme::control_hover()))
            .cursor_pointer()
            .child(
                div()
                    .size(px(8.))
                    .rounded_full()
                    .flex_none()
                    .bg(wave::colour(project, track)),
            )
            .child(div().flex_1().min_w_0().truncate().child(name.clone()))
            .when(id.is_some(), |d| {
                d.child(dim().max_w(px(100.)).truncate().child(t.name.clone()))
            })
            .child(dim().flex_none().child(label))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(Request::Reveal(track, id))));
        div().child(widgets::findable(
            button,
            format!("file-region-{index}-{j}"),
            name.clone(),
        ))
    }

    fn line(&self, i: usize, cx: &Context<Self>) -> Div {
        let (index, first) = self.lines[i];
        let Some(j) = first else {
            return self.file(index, cx);
        };
        let parts = &self.parts[&self.row(index).audio.file];
        div()
            .h(px(LINE))
            .bg(theme::lane())
            .children((j..(j + 2).min(parts.len())).map(|k| self.part(index, k, &parts[k], cx)))
    }

    fn large_wave(&self, row: &Row, frames: u64, cx: &Context<Self>) -> Stateful<Div> {
        let file = row.audio.file;
        let w = self.document.read(cx);
        let bounds = self.waves.bounds.clone();
        let wave = div()
            .id("file-wave")
            .debug_selector(|| "file-wave".into())
            .relative()
            .h(px(64.))
            .flex_none()
            .child(self.waves.draw(row, w, 0..frames, 335))
            .child(
                canvas(move |b, _, _| bounds.set(b), |_, _, _, _| ())
                    .absolute()
                    .inset_0(),
            )
            .when(is_playable(w, file), |d| {
                d.cursor_pointer()
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        let b = this.waves.bounds.get();
                        let x = (event.position().x - b.left()) / b.size.width;
                        let at = (f64::from(x.clamp(0., 1.)) * frames as f64) as u64;
                        cx.emit(Request::Play(file, Some(at.min(frames.saturating_sub(1)))));
                    }))
            });
        widgets::findable(wave, "file-wave", t!("Play from here"))
    }

    fn detail(&self, large: bool, cx: &Context<Self>) -> Div {
        let card = div()
            .flex_none()
            .px_3()
            .py_2()
            .overflow_hidden()
            .bg(theme::card())
            .border_t_1()
            .border_color(theme::border())
            .flex()
            .flex_col()
            .justify_between()
            .h(px(if large { DETAIL } else { 138. }));
        let Some(index) = self.index() else {
            return card.child(dim().child(t!("Select an audio file.")));
        };
        let row = self.row(index);
        let audio = &row.audio;
        let file = audio.file;
        let w = self.document.read(cx);
        let project = w.project();
        let frames = w.session().file_frames(file).unwrap_or(audio.frames);
        let takes = audio
            .regions
            .iter()
            .filter_map(|&id| project.takes_of(project.clip(id)?))
            .flat_map(|folder| &folder.takes)
            .filter(|t| project.recording(t.source).is_some_and(|r| r.file == file))
            .map(|t| t.id)
            .collect::<HashSet<_>>()
            .len();
        let head = horizontal()
            .gap_2()
            .child(whole_name(
                title()
                    .id("file-title")
                    .min_w_0()
                    .truncate()
                    .child(audio.name.clone()),
                &audio.name,
            ))
            .when(takes > 1, |d| {
                d.child(
                    dim()
                        .flex_none()
                        .rounded_md()
                        .px_1()
                        .bg(theme::control())
                        .child(t!("{n} takes", n = takes)),
                )
            })
            .child(div().flex_1())
            .child(dim().flex_none().child(length(frames)));
        let (who, date) = (&row.who, date(row, true));
        let byline = match audio.imported {
            true => t!("Imported by {who} · {date}", who, date),
            false => t!("Recorded by {who} · {date}", who, date),
        };
        let buttons = horizontal()
            .justify_between()
            .child(
                self.play_button("file-play".into(), file, None, cx)
                    .when(!is_playable(w, file), |d| d.opacity(DIMMED)),
            )
            .child(
                widgets::button("file-add", t!("Add at Playhead"))
                    .h(px(28.))
                    .tooltip(widgets::tip(t!(
                        "Add at Playhead   {key}",
                        key = written("cmd-enter")
                    )))
                    // A click still says why.
                    .when(window::available(w, file).is_err(), |d| d.opacity(DIMMED))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(Request::Add(file)))),
            );
        card.child(head)
            .when(large, |d| d.child(self.large_wave(row, frames, cx)))
            .child(
                dim()
                    .truncate()
                    .child(widgets::text("file-facts", facts(w, file))),
            )
            .child(
                horizontal()
                    .gap_2()
                    .child(badge(row, w, 18.))
                    .child(dim().min_w_0().truncate().child(byline)),
            )
            .child(buttons)
            .child(
                dim()
                    .text_right()
                    .child(widgets::text("file-destination", self.hint.clone()).truncate()),
            )
    }
}

impl Render for AudioPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .text_size(px(13.))
            .text_color(theme::text())
            .track_focus(&self.focus)
            .border_1()
            .border_color(theme::panel())
            .focus(|s| s.border_color(theme::focus()))
            .key_context(match self.menu.is_some() {
                // The menu gets Return and the arrows.
                true => "TextField",
                false => "AudioList",
            })
            .on_key_down(cx.listener(Self::key));
        let query = self.search.read(cx).text();
        if self.rows.is_empty()
            && query.is_empty()
            && !self.search.focus_handle(cx).is_focused(window)
        {
            return root
                .child(widgets::panel_title(t!("Project Audio")))
                .child(self.empty(cx));
        }
        let large = window.viewport_size().height >= px(BARS_HEIGHT + HEADER + 3. * LINE + DETAIL);
        let mut body = div()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .bg(theme::lane_alternate());
        if self.lines.is_empty() {
            let (id, text) = self.nothing(cx);
            body = body.child(dim().p_3().child(widgets::text(id, text).truncate()));
        } else {
            let list = uniform_list(
                "project-audio",
                self.lines.len(),
                cx.processor(|this, range: Range<usize>, _, cx| {
                    // GPUI measures a row before it asks for the range on screen.
                    this.visible = Some(range.clone());
                    range.map(|i| this.line(i, cx)).collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.scroll)
            .size_full();
            body = body.child(list);
        }
        root.child(self.header(cx))
            .child(body)
            .child(self.detail(large, cx))
    }
}

#[cfg(test)]
#[test]
fn a_name_that_is_longer_in_small_letters_marks_no_wrong_place() {
    assert_eq!(found("Voice BC", "b vo"), [0..2, 6..7]);
    // Its first letter becomes three bytes.
    assert!(found("İABC", "b").is_empty());
}
