//! Disk usage's clean-up tabs: the large files, the old files of Downloads, and the space per kind. One view serves the three, as
//! only one of them is on screen. What is listed comes from [`rf_win::cleanup`], worked out off the interface thread from the tree
//! the page has already scanned. Nothing is ticked to begin with, and what the person ticks goes to the Recycle Bin the way the
//! Duplicates tab sends it: asked first, each file checked again right before, nothing moved when a drive has no bin.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use gpui_kit::assets::IconName as L;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rf_core::format;
use rf_win::cleanup::{self, Item as Found};

use crate::disk_dupes::{btn, unchanged_after_confirmation};
use crate::disk_usage::{DiskEvent, DiskUsageView};
use crate::fluent_menu::{self, Item, Menu, MenuIcon};
use crate::icons::{self, Category};
use crate::t;
use crate::theme::{self, Palette};

const ROW_H: f32 = 34.;
/// Rows listed at most: the biggest ones.
const ROWS_MAX: usize = 500;
/// A file of Downloads not changed for this long is old.
const OLD_DAYS: u64 = 90;
const MB: u64 = 1024 * 1024;
/// The least sizes to choose from, and the one to begin with.
const SIZES: [u64; 4] = [50 * MB, 100 * MB, 500 * MB, 1024 * MB];
const SIZE_START: u64 = 100 * MB;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Large,
    OldDownloads,
    Kinds,
}

/// The kinds a person tells files apart by: fewer than the icons' categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Kind {
    Videos,
    Pictures,
    Music,
    Documents,
    Archives,
    Programs,
    Other,
}

impl Kind {
    pub(crate) const ALL: [Kind; 7] = [Kind::Videos, Kind::Pictures, Kind::Music, Kind::Documents, Kind::Archives, Kind::Programs, Kind::Other];

    pub(crate) fn of(name: &str) -> Kind {
        match category(name) {
            Category::Video => Kind::Videos,
            Category::Image => Kind::Pictures,
            Category::Audio => Kind::Music,
            Category::Document | Category::Spreadsheet | Category::Pdf | Category::Text => Kind::Documents,
            Category::Archive => Kind::Archives,
            Category::Executable => Kind::Programs,
            Category::Code | Category::Folder | Category::Other => Kind::Other,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Kind::Videos => t!("Videolar"),
            Kind::Pictures => t!("Resimler"),
            Kind::Music => t!("Müzik"),
            Kind::Documents => t!("Belgeler"),
            Kind::Archives => t!("Arşivler"),
            Kind::Programs => t!("Programlar"),
            Kind::Other => t!("Başka türler"),
        }
    }

    /// The category whose icon and colour stand for the kind.
    fn look(self) -> Category {
        match self {
            Kind::Videos => Category::Video,
            Kind::Pictures => Category::Image,
            Kind::Music => Category::Audio,
            Kind::Documents => Category::Document,
            Kind::Archives => Category::Archive,
            Kind::Programs => Category::Executable,
            Kind::Other => Category::Other,
        }
    }
}

fn category(name: &str) -> Category {
    name.rsplit_once('.').map_or(Category::Other, |(_, e)| icons::category_for_ext(&e.to_ascii_lowercase()))
}

/// Whether `path` is a drive's root (`C:\`): there the page opens on the large files, in a folder on the map.
pub(crate) fn is_drive_root(path: &Path) -> bool {
    let s = path.to_string_lossy();
    let b = s.as_bytes();
    matches!(b.len(), 2 | 3) && b[0].is_ascii_alphabetic() && b[1] == b':' && (b.len() == 2 || matches!(b[2], b'\\' | b'/'))
}

/// The drive Windows is on: where the sidebar's Clean up goes.
pub(crate) fn system_drive() -> PathBuf {
    let d = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    PathBuf::from(format!("{}\\", d.trim_end_matches('\\')))
}

/// What the lists are made from: when one of these changes, they are made again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Query {
    page: Page,
    min: u64,
    kind: Option<Kind>,
    /// (the scan's stamp, the folder shown in it)
    tree: (u64, u32),
}

struct Loaded {
    files: Vec<Found>,
    kinds: Vec<(Kind, u64, u32)>,
    /// (free, total) of the drive.
    space: Option<(u64, u64)>,
}

/// What is ticked: the path, with the size and time the file was listed with, so that a tick never stands for another content. A new question (another tab, size or kind) starts with nothing ticked, so a file that is no longer on
/// screen can never go with the others; the same question asked again (after a scan or a deletion) keeps what is still listed.
#[derive(Default)]
struct Ticks(HashMap<PathBuf, (u64, u64)>);

impl Ticks {
    fn has(&self, f: &Found) -> bool {
        self.0.get(&f.path) == Some(&(f.size, f.modified))
    }

    fn toggle(&mut self, f: &Found) {
        if self.0.remove(&f.path).is_none() {
            self.0.insert(f.path.clone(), (f.size, f.modified));
        }
    }

    fn listed(&mut self, files: &[Found]) {
        let now: HashMap<&Path, (u64, u64)> = files.iter().map(|f| (f.path.as_path(), (f.size, f.modified))).collect();
        self.0.retain(|p, seen| now.get(p.as_path()) == Some(seen));
    }
}

pub struct CleanupView {
    parent: WeakEntity<DiskUsageView>,
    page: Page,
    min: u64,
    kind: Option<Kind>,
    asked: Option<Query>,
    files: Vec<Found>,
    kinds: Vec<(Kind, u64, u32)>,
    space: Option<(u64, u64)>,
    ticks: Ticks,
    loading: bool,
    checking: bool,
    /// One line on what the last action did.
    note: Option<String>,
    scroll: UniformListScrollHandle,
    _load: Option<Task<()>>,
}

impl EventEmitter<DiskEvent> for CleanupView {}

impl CleanupView {
    pub fn new(parent: WeakEntity<DiskUsageView>, page: Page) -> Self {
        Self {
            parent,
            page,
            min: SIZE_START,
            kind: None,
            asked: None,
            files: Vec::new(),
            kinds: Vec::new(),
            space: None,
            ticks: Ticks::default(),
            loading: false,
            checking: false,
            note: None,
            scroll: UniformListScrollHandle::new(),
            _load: None,
        }
    }

    pub(crate) fn show(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.page != page {
            self.page = page;
            self.asks_anew(cx);
        }
    }

    /// Another question: nothing stays ticked, and the old answer leaves the screen.
    fn asks_anew(&mut self, cx: &mut Context<Self>) {
        self.ticks = Ticks::default();
        self.files.clear();
        self.note = None;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn set_min(&mut self, min: u64, cx: &mut Context<Self>) {
        if self.min != min {
            self.min = min;
            self.asks_anew(cx);
        }
    }

    fn set_kind(&mut self, kind: Option<Kind>, cx: &mut Context<Self>) {
        if self.kind != kind {
            self.kind = kind;
            self.asks_anew(cx);
        }
    }

    /// Makes the lists when what they are made from is not what is on screen (called as the view is drawn).
    fn keep_up(&mut self, cx: &mut Context<Self>) {
        let Some(parent) = self.parent.upgrade() else { return };
        let parent = parent.read(cx);
        let Some((tree, under, _)) = parent.search_target() else { return };
        let q = Query { page: self.page, min: self.min, kind: self.kind, tree: (parent.stamp(), under) };
        if self.asked == Some(q) {
            return;
        }
        self.asked = Some(q);
        self.loading = true;
        self._load = Some(cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_spawn(async move {
                    let roots = rf_win::duplicates::protected_roots();
                    let files = match q.page {
                        Page::Large => cleanup::largest(&tree, under, q.min, ROWS_MAX, &roots, &|n| q.kind.is_none_or(|k| Kind::of(n) == k)),
                        Page::OldDownloads => {
                            let before = cleanup::filetime(SystemTime::now() - Duration::from_secs(OLD_DAYS * 86400));
                            downloads().map(|d| cleanup::old_files(&d, before, ROWS_MAX, &roots)).unwrap_or_default()
                        }
                        Page::Kinds => Vec::new(),
                    };
                    let kinds = if q.page == Page::Kinds { cleanup::by_kind(&tree, under, &Kind::of) } else { Vec::new() };
                    Loaded { files, kinds, space: rf_win::drives::space_of(tree.root_path()) }
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                v.ticks.listed(&loaded.files);
                v.files = loaded.files;
                v.kinds = loaded.kinds;
                v.space = loaded.space;
                v.loading = false;
                cx.notify();
            });
        }));
    }

    fn ticked(&self) -> Vec<(PathBuf, u64, u64, u64)> {
        self.files.iter().filter(|f| self.ticks.has(f)).map(|f| (f.path.clone(), f.size, f.modified, f.size)).collect()
    }

    fn tick_all(&mut self, cx: &mut Context<Self>) {
        if self.ticks.0.is_empty() {
            self.ticks.0 = self.files.iter().map(|f| (f.path.clone(), (f.size, f.modified))).collect();
        } else {
            self.ticks.0.clear();
        }
        cx.notify();
    }

    fn left_alone(changed: usize) -> Option<String> {
        match changed {
            0 => None,
            1 => Some(t!("1 dosya aramadan sonra değişti, ona dokunulmadı.").to_string()),
            n => Some(t!("{n} dosya aramadan sonra değişti, onlara dokunulmadı.").replace("{n}", &n.to_string())),
        }
    }

    /// The ticked files to the Recycle Bin: checked, asked, checked again, then sent the usual way (Ctrl+Z puts them back).
    fn recycle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ticked = self.ticked();
        if ticked.is_empty() || self.checking {
            return;
        }
        self.checking = true;
        self.note = None;
        cx.notify();
        let window = window.window_handle();
        cx.spawn(async move |this, cx| {
            let (same, bytes, changed, no_bin) = cx
                .background_spawn(async move {
                    let (same, changed) = unchanged_after_confirmation(ticked, rf_win::duplicates::unchanged);
                    let paths: Vec<PathBuf> = same.iter().map(|(p, ..)| p.clone()).collect();
                    let bytes: u64 = same.iter().map(|(.., frees)| frees).sum();
                    let no_bin = paths.iter().any(|p| rf_win::localized::is_network(p)) || rf_win::fastrecycle::bin_refuses_any(&paths);
                    (same, bytes, changed, no_bin)
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                v.checking = false;
                v.note = Self::left_alone(changed);
                if changed > 0 {
                    // listed again as they are now, no longer ticked
                    v.asked = None;
                }
                cx.notify();
                if same.is_empty() {
                    return;
                }
                if no_bin {
                    v.note = Some(t!("Hiçbir şey taşınmadı: bu dosyaların bir sürücüsünde Geri Dönüşüm Kutusu yok ya da kutusu onları kalıcı olarak silerdi.").to_string());
                    return;
                }
                let me = cx.entity().downgrade();
                let _ = window.update(cx, |_, window, cx| {
                    let msg = t!("{items} ({size}) Geri Dönüşüm Kutusu'na taşınacak. Yer, kutu boşaltılınca açılır.")
                        .replace("{items}", &crate::i18n::items(same.len()))
                        .replace("{size}", &format::size(bytes));
                    crate::prompt::show(
                        t!("Seçilen dosyalar Geri Dönüşüm Kutusu'na taşınsın mı?"),
                        Some(msg),
                        None,
                        vec![crate::prompt::Button::new(t!("Geri Dönüşüm Kutusu'na taşı"), crate::prompt::Kind::Primary, move |_, _, cx| {
                        let (candidates, me) = (same.clone(), me.clone());
                        cx.spawn(async move |cx| {
                            let (same, changed) =
                                cx.background_executor().spawn(async move { unchanged_after_confirmation(candidates, rf_win::duplicates::unchanged) }).await;
                            let paths: Vec<PathBuf> = same.into_iter().map(|(p, ..)| p).collect();
                            cx.update(|cx| {
                                let _ = me.update(cx, |v, cx| {
                                    // (what the first check said stays when this one has nothing to add)
                                    if changed > 0 {
                                        v.note = Self::left_alone(changed);
                                    }
                                    v.files.retain(|f| !paths.contains(&f.path));
                                    let files = std::mem::take(&mut v.files);
                                    v.ticks.listed(&files);
                                    v.files = files;
                                    cx.notify();
                                });
                                if !paths.is_empty() {
                                    crate::status_center::delete(cx, paths, false);
                                }
                            });
                        })
                        .detach();
                        Ok(())
                    }), crate::prompt::Button::cancel()],
                        window,
                        cx,
                    );
                });
            });
        })
        .detach();
    }

    fn file_menu(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        let open = path.clone();
        let items = vec![
            Item::action(t!("Aç"), MenuIcon::Lucide(L::SquareArrowOutUpRight), move |_, cx| crate::folder_view::open_in_background(open.clone(), cx)),
            Item::action(t!("Klasörde göster"), MenuIcon::Lucide(L::FolderSearch), move |_, cx| {
                let _ = me.update(cx, |_, cx| cx.emit(DiskEvent::ShowInFolder(path.clone())));
            }),
        ];
        fluent_menu::show(Menu { quick: Vec::new(), items }, window.mouse_position(), window, cx);
    }

    fn open_kind(&mut self, kind: Kind, cx: &mut Context<Self>) {
        self.page = Page::Large;
        self.kind = Some(kind);
        self.asks_anew(cx);
        let _ = self.parent.update(cx, |v, cx| v.large_shown(cx));
    }
}

fn downloads() -> Option<PathBuf> {
    rf_win::known::KnownFolder::Downloads.path()
}

/// "≥ 100 MB", "≥ 1 GB".
fn size_label(bytes: u64) -> String {
    if bytes >= 1024 * MB { format!("≥ {} GB", bytes / (1024 * MB)) } else { format!("≥ {} MB", bytes / MB) }
}

impl CleanupView {
    fn chip(&self, id: impl Into<ElementId>, p: &Palette, label: impl Into<SharedString>, on: bool) -> Stateful<Div> {
        div()
            .id(id)
            .h(px(26.))
            .px_2p5()
            .flex()
            .items_center()
            .rounded_full()
            .border_1()
            .text_xs()
            .whitespace_nowrap()
            .cursor_pointer()
            .when(on, |d| d.bg(p.selection).border_color(p.accent).text_color(p.text))
            .when(!on, |d| d.border_color(p.border).text_color(p.text_secondary).hover(|s| s.bg(p.hover)))
            .child(label.into())
    }

    fn render_bar(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let ticked = self.ticked();
        let bytes: u64 = ticked.iter().map(|(.., b)| b).sum();
        let title = match self.page {
            Page::Large => t!("Büyük dosyalar"),
            Page::OldDownloads => t!("90 gündür değişmeyen indirilenler"),
            Page::Kinds => t!("Yer neye gidiyor"),
        };
        let space = self.space.map(|(free, total)| {
            t!("{used} dolu, {free} boş").replace("{used}", &format::size(total.saturating_sub(free))).replace("{free}", &format::size(free))
        });
        let full = self.space.map_or(0., |(free, total)| if total > 0 { 1. - free as f32 / total as f32 } else { 0. });
        let lists = self.page != Page::Kinds;
        let one = (ticked.len() == 1).then(|| ticked[0].0.clone());
        let can = !ticked.is_empty() && !self.checking;
        let recycle = if ticked.is_empty() {
            t!("Geri Dönüşüm Kutusu'na taşı").to_string()
        } else {
            t!("{n} öğeyi Geri Dönüşüm Kutusu'na taşı ({size})").replace("{n}", &ticked.len().to_string()).replace("{size}", &format::size(bytes))
        };
        h_flex()
            .px_4()
            .py_3()
            .gap_2()
            .items_center()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(title))
                    .when_some(space, |d, s| {
                        d.child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(div().w(px(120.)).h(px(4.)).flex_shrink_0().rounded_full().bg(p.pressed).child(div().h_full().rounded_full().bg(p.accent).w(relative(full.clamp(0., 1.)))))
                                .child(div().text_xs().text_color(p.text_secondary).whitespace_nowrap().child(s)),
                        )
                    }),
            )
            .when(lists && !self.files.is_empty(), |d| {
                let label = if ticked.is_empty() { t!("Tümünü seç") } else { t!("Seçimi temizle") };
                d.child(btn("cl-all", p, label, false, true).on_click(cx.listener(|v, _, _, cx| v.tick_all(cx))))
                    .when_some(one, |d, path| {
                        d.child(btn("cl-show", p, t!("Klasörde göster"), false, true).on_click(cx.listener(move |_, _, _, cx| cx.emit(DiskEvent::ShowInFolder(path.clone())))))
                    })
                    .child(btn("cl-recycle", p, recycle, true, can).when(can, |b| b.on_click(cx.listener(|v, _, window, cx| v.recycle(window, cx)))))
            })
    }

    fn render_filters(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let mut row = h_flex().px_4().pb_3().gap_1p5().flex_wrap();
        for (i, min) in SIZES.into_iter().enumerate() {
            row = row.child(self.chip(("cl-size", i), p, size_label(min), self.min == min).on_click(cx.listener(move |v, _, _, cx| v.set_min(min, cx))));
        }
        row = row.child(div().w(px(1.)).h(px(18.)).mx_1().bg(p.divider));
        row = row.child(self.chip("cl-kind-all", p, t!("Tümü"), self.kind.is_none()).on_click(cx.listener(|v, _, _, cx| v.set_kind(None, cx))));
        for (i, k) in Kind::ALL.into_iter().enumerate() {
            row = row.child(self.chip(("cl-kind", i), p, k.title(), self.kind == Some(k)).on_click(cx.listener(move |v, _, _, cx| v.set_kind(Some(k), cx))));
        }
        row.items_center()
    }

    fn render_rows(&mut self, range: std::ops::Range<usize>, p: &Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        range
            .filter_map(|i| {
                let f = self.files.get(i)?;
                let on = self.ticks.has(f);
                let name = f.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let dir = f.path.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
                let cat = category(&name);
                let (click, menu) = (f.clone(), f.path.clone());
                Some(
                    h_flex()
                        .id(("cl-file", i))
                        .w_full()
                        .h(px(ROW_H))
                        .px_3()
                        .gap_2p5()
                        .items_center()
                        .rounded(theme::RADIUS_SM)
                        .text_sm()
                        .cursor_pointer()
                        .when(on, |d| d.bg(p.selection))
                        .when(!on, |d| d.hover(|s| s.bg(p.hover)))
                        .child(
                            div()
                                .size(px(16.))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(4.))
                                .border_1()
                                .when(on, |d| d.bg(p.accent).border_color(p.accent).child(Icon::new(L::Check).size(px(11.)).text_color(p.accent_text)))
                                .when(!on, |d| d.border_color(p.text_tertiary)),
                        )
                        .child(Icon::new(icons::icon_for(cat)).size(px(16.)).flex_shrink_0().text_color(theme::kind_color(cat, p.dark)))
                        .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().text_color(p.text).child(name))
                        .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().text_xs().text_color(p.text_tertiary).child(dir))
                        .child(div().w(px(130.)).flex_shrink_0().text_xs().text_color(p.text_secondary).whitespace_nowrap().child(format::datetime(format::filetime_to_unix_ms(f.modified))))
                        .child(div().w(px(80.)).flex_shrink_0().text_right().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(format::size(f.size)))
                        .on_click(cx.listener(move |v, ev: &ClickEvent, _, cx| {
                            if ev.click_count() >= 2 {
                                crate::folder_view::open_in_background(click.path.clone(), cx);
                            } else {
                                v.ticks.toggle(&click);
                                cx.notify();
                            }
                        }))
                        .on_mouse_down(MouseButton::Right, cx.listener(move |v, _: &MouseDownEvent, window, cx| v.file_menu(menu.clone(), window, cx)))
                        .into_any_element(),
                )
            })
            .collect()
    }

    fn render_kinds(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let total: u64 = self.kinds.iter().map(|(_, b, _)| b).sum();
        let most = self.kinds.first().map_or(1, |(_, b, _)| *b).max(1);
        let mut col = v_flex().id("cl-kinds").flex_1().min_h_0().overflow_y_scroll().px_2().gap_1();
        for (i, &(kind, bytes, files)) in self.kinds.iter().enumerate() {
            let cat = kind.look();
            let share = crate::i18n::pct((bytes as f64 * 100. / total.max(1) as f64).round() as f32);
            col = col.child(
                h_flex()
                    .id(("cl-kind-row", i))
                    .h(px(48.))
                    .flex_shrink_0()
                    .px_3()
                    .gap_3()
                    .items_center()
                    .rounded(theme::RADIUS_SM)
                    .cursor_pointer()
                    .hover(|s| s.bg(p.hover))
                    .on_click(cx.listener(move |v, _, _, cx| v.open_kind(kind, cx)))
                    .child(Icon::new(icons::icon_for(cat)).size(px(20.)).text_color(theme::kind_color(cat, p.dark)))
                    .child(div().w(px(120.)).flex_shrink_0().text_sm().text_color(p.text).child(kind.title()))
                    .child(div().flex_1().h(px(8.)).rounded_full().bg(p.pressed).child(div().h_full().rounded_full().bg(theme::kind_color(cat, p.dark)).w(relative((bytes as f32 / most as f32).clamp(0., 1.)))))
                    .child(div().w(px(44.)).flex_shrink_0().text_xs().text_right().text_color(p.text_tertiary).child(share))
                    .child(div().w(px(110.)).flex_shrink_0().text_xs().text_right().text_color(p.text_tertiary).child(format!("{} {}", crate::bench_view::count(files as u64), t!("dosya"))))
                    .child(div().w(px(84.)).flex_shrink_0().text_sm().text_right().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(format::size(bytes)))
                    .child(Icon::new(L::ChevronRight).size(px(14.)).text_color(p.text_tertiary)),
            );
        }
        col.into_any_element()
    }
}

impl Render for CleanupView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.keep_up(cx);
        let p = Palette::for_window(window);
        let empty = if self.page == Page::Kinds { self.kinds.is_empty() } else { self.files.is_empty() };
        let body = if empty {
            let line = if self.loading { t!("Dosyalar listeleniyor…") } else { t!("Burada temizlenecek bir şey yok.") };
            v_flex().flex_1().items_center().justify_center().child(div().text_sm().text_color(p.text_tertiary).child(line)).into_any_element()
        } else if self.page == Page::Kinds {
            self.render_kinds(&p, cx)
        } else {
            uniform_list("cl-rows", self.files.len(), cx.processor(move |v, range: std::ops::Range<usize>, _, cx| v.render_rows(range, &p, cx)))
                .track_scroll(&self.scroll)
                .flex_1()
                .min_h_0()
                .px_2()
                .into_any_element()
        };
        let hint = match self.page {
            Page::Kinds => t!("Bir türe tıklayınca o türün büyük dosyaları listelenir."),
            _ => t!("Windows ve Program Files klasörleri listelenmez. AppData'daki dosyalar bir uygulamaya aittir: silmeden önce bakın."),
        };
        v_flex()
            .size_full()
            .child(self.render_bar(&p, cx))
            .when(self.page == Page::Large, |d| d.child(self.render_filters(&p, cx)))
            .children(self.note.clone().map(|n| div().mx_4().mb_2().px_3().py_1p5().rounded(theme::RADIUS_SM).bg(p.hover).text_xs().text_color(p.text).child(n)))
            .child(body)
            .child(div().px_4().py_1p5().border_t_1().border_color(p.divider).text_xs().text_color(p.text_tertiary).child(hint))
    }
}

#[cfg(test)]
mod tests {
    // (not `super::*`: gpui's `test` macro would take the place of `#[test]`)
    use super::{Found, Kind, Ticks, is_drive_root, size_label};
    use std::path::Path;

    fn found(p: &str) -> Found {
        Found { path: p.into(), size: 1, modified: 1 }
    }

    #[test]
    fn only_a_whole_drive_opens_on_the_large_files() {
        assert!(is_drive_root(Path::new("C:\\")) && is_drive_root(Path::new("d:")));
        assert!(!is_drive_root(Path::new("C:\\Users")) && !is_drive_root(Path::new("\\\\pc\\share")) && !is_drive_root(Path::new("")));
    }

    #[test]
    fn a_file_that_left_the_list_is_not_ticked_any_more() {
        let mut t = Ticks::default();
        t.toggle(&found("a"));
        t.toggle(&found("b"));
        t.listed(&[found("b"), found("c")]);
        assert!(t.has(&found("b")) && !t.has(&found("a")) && !t.has(&found("c")));
        t.toggle(&found("b"));
        assert!(t.0.is_empty());
    }

    #[test]
    fn a_file_that_changed_since_it_was_ticked_is_not_ticked_any_more() {
        let mut t = Ticks::default();
        t.toggle(&found("a"));
        let changed = Found { modified: 2, ..found("a") };
        assert!(!t.has(&changed));
        t.listed(&[changed]);
        assert!(t.0.is_empty());
    }

    #[test]
    fn kinds_go_by_the_extension() {
        assert_eq!(Kind::of("Holiday.MP4"), Kind::Videos);
        assert_eq!(Kind::of("setup.iso"), Kind::Archives);
        assert_eq!(Kind::of("report.pdf"), Kind::Documents);
        assert_eq!(Kind::of("no extension"), Kind::Other);
        assert_eq!((size_label(100 << 20), size_label(1 << 30)), ("≥ 100 MB".to_string(), "≥ 1 GB".to_string()));
    }

    #[test]
    fn every_text_has_its_english_pair() {
        let en: std::collections::HashSet<&str> = crate::i18n_en::EN.iter().map(|(k, _)| *k).collect();
        // the texts of this file and of the page that holds it, read from the sources so that none is forgotten
        for src in [include_str!("cleanup_view.rs"), include_str!("disk_usage.rs")] {
            let mark = concat!("t", "!(\"");
            for (at, _) in src.match_indices(mark) {
                // (not `format!`)
                if src[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                let text = src[at + mark.len()..].split('"').next().unwrap();
                assert!(en.contains(text), "no English for {text}");
            }
        }
    }
}
