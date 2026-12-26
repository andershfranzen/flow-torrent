mod components;
use components::*;
mod dialogs;
mod discovery;
mod engine;
mod preferences;
mod transfers;
use anyhow::Result;
use engine::*;
use gtk::{Box as Panel, Button, Label, Orientation::*, Window, gdk, gio, glib, prelude::*};
use librqbit::Session;
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::Duration,
};
use transfers::Row;

fn panel(vertical: bool, gap: i32) -> Panel {
    Panel::new(if vertical { Vertical } else { Horizontal }, gap)
}
fn pad(w: &impl IsA<gtk::Widget>, n: i32) {
    w.set_margin_start(n);
    w.set_margin_end(n);
    w.set_margin_top(n);
    w.set_margin_bottom(n)
}
fn label(s: &str, style: &str) -> Label {
    let l = Label::new(Some(s));
    l.set_xalign(0.);
    if !style.is_empty() {
        l.add_css_class(style)
    }
    l
}
fn button(s: &str, action: impl Fn() + 'static) -> Button {
    let b = Button::with_label(s);
    b.connect_clicked(move |_| action());
    b
}
fn icon(name: &str, tip: &str, action: impl Fn() + 'static) -> Button {
    let b = Button::from_icon_name(name);
    b.connect_clicked(move |_| action());
    b.set_tooltip_text(Some(tip));
    b.add_css_class("flat");
    b
}
fn flex(w: &impl IsA<gtk::Widget>) {
    w.set_hexpand(true)
}
fn clip(l: &Label) {
    l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    l.set_max_width_chars(1);
    flex(l)
}
fn scroll(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .child(child)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build()
}
fn error(w: &impl IsA<Window>, msg: impl std::fmt::Display) {
    gtk::AlertDialog::builder()
        .message("Flow")
        .detail(msg.to_string())
        .build()
        .show(Some(w))
}
fn work<T: Send + 'static>(
    w: &impl IsA<Window>,
    task: impl Future<Output = Result<T>> + Send + 'static,
    done: impl FnOnce(T) + 'static,
) {
    let w = w.clone();
    let join = tokio::spawn(task);
    glib::spawn_future_local(async move {
        match join.await.map_err(anyhow::Error::from).and_then(|r| r) {
            Ok(t) => done(t),
            Err(e) => error(&w, format!("{e:#}")),
        }
    });
}
type Ui = Rc<App>;

fn can_resume(job: &Job) -> bool {
    job.is_paused() || job.with_state(|s| matches!(s, librqbit::ManagedTorrentState::Error(_)))
}

struct App {
    win: gtk::ApplicationWindow,
    session: Arc<Session>,
    cfg: RefCell<Config>,
    filter: Cell<usize>,
    query: gtk::SearchEntry,
    sort: gtk::DropDown,
    list: Panel,
    lookups: Panel,
    transfers: gtk::ScrolledWindow,
    pending: RefCell<std::collections::HashSet<String>>,
    lan_enabled: bool,
    nodes: Cell<Option<(usize, usize)>>,
    empty: Panel,
    empty_title: Label,
    empty_hint: Label,
    empty_action: Button,
    bulk: Panel,
    rows: RefCell<HashMap<usize, Row>>,
    selected: Cell<Option<usize>>,
    metrics: Vec<Label>,
    notes: Vec<Label>,
    graphs: Vec<History>,
    gauges: Vec<Meter>,
    toast: gtk::Revealer,
    message: Label,
    notice: Cell<u64>,
    footer: Label,
    monitor: RefCell<Option<gio::FileMonitor>>,
    busy: Cell<bool>,
}
impl App {
    fn update_empty(&self, count: usize, show: bool) {
        self.bulk.set_sensitive(count > 0);
        self.empty.set_visible(show);
        if !show {
            return;
        }
        let (title, hint, action) = if count == 0 {
            (
                "No transfers yet",
                "Drop a torrent here or paste a magnet link with Ctrl+V",
                "Open torrent file",
            )
        } else {
            (
                "No matching transfers",
                "Try another search or clear the current filters.",
                "Clear filters",
            )
        };
        if self.empty_title.label() != title {
            self.empty_title.set_label(title);
            self.empty_hint.set_label(hint);
            self.empty_action.set_label(action);
        }
    }

    fn focus_row(&self, from: Option<&gtk::Widget>, forward: bool) {
        let step = |row: &gtk::Widget| {
            if forward {
                row.next_sibling()
            } else {
                row.prev_sibling()
            }
        };
        let mut next = match from {
            Some(row) => step(row),
            None if forward => self.list.first_child(),
            None => self.list.last_child(),
        };
        while let Some(row) = next {
            if row.is_visible() && row.grab_focus() {
                break;
            }
            next = step(&row);
        }
    }

    fn dashboard_key(self: &Ui, key: gdk::Key, mods: gdk::ModifierType) -> glib::Propagation {
        use glib::Propagation::{Proceed, Stop};
        let focus = GtkWindowExt::focus(&self.win);
        if let Some(w) = &focus
            && (w.is::<gtk::Editable>()
                || w.ancestor(gtk::Popover::static_type()).is_some()
                || w.is_ancestor(&self.query))
        {
            return Proceed;
        }
        let mods = mods & gtk::accelerator_get_default_mod_mask();
        if mods == gdk::ModifierType::CONTROL_MASK {
            match key.to_lower() {
                gdk::Key::o => self.pick_file(),
                gdk::Key::n => self.add_dialog(String::new()),
                gdk::Key::f => {
                    self.query.grab_focus();
                    self.query.select_region(0, -1);
                }
                gdk::Key::q => self.win.close(),
                gdk::Key::v => self.paste_transfer(),
                _ => return Proceed,
            }
            return Stop;
        }
        // A selected row can remain highlighted while a button, dropdown or
        // lookup has focus. Only a focused row owns transfer shortcuts.
        let Some(row) = focus.filter(|w| w.parent().as_ref() == Some(self.list.upcast_ref()))
        else {
            return Proceed;
        };
        if !mods.is_empty() {
            return Proceed;
        }
        match key {
            gdk::Key::Up => self.focus_row(Some(&row), false),
            gdk::Key::Down => self.focus_row(Some(&row), true),
            gdk::Key::Home => self.focus_row(None, true),
            gdk::Key::End => self.focus_row(None, false),
            _ => {
                let Some(h) = self
                    .selected
                    .get()
                    .and_then(|id| self.session.get(id.into()))
                else {
                    return Proceed;
                };
                match key {
                    gdk::Key::space => self.toggle(h),
                    gdk::Key::Return | gdk::Key::KP_Enter => self.details(h),
                    gdk::Key::Delete => self.remove(h),
                    _ => return Proceed,
                }
            }
        }
        Stop
    }

    fn notify(self: &Ui, text: &str) {
        self.message.set_text(text);
        self.toast.set_reveal_child(true);
        let n = self.notice.get() + 1;
        self.notice.set(n);
        let app = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(2100), move || {
            if app.notice.get() == n {
                app.toast.set_reveal_child(false)
            }
        });
    }
    fn apply_limits(&self) {
        let limits = self.cfg.borrow().limits();
        let current = self.session.ratelimits.get_config();
        if current.upload_bps != limits.upload_bps {
            self.session.ratelimits.set_upload_bps(limits.upload_bps)
        }
        if current.download_bps != limits.download_bps {
            self.session
                .ratelimits
                .set_download_bps(limits.download_bps)
        }
    }
    fn monitor(self: &Ui) {
        if let Some(old) = self.monitor.take() {
            old.cancel();
        }
        let cfg = self.cfg.borrow();
        if cfg.watch.is_empty() {
            return;
        }
        let dir = gio::File::for_path(&cfg.watch);
        let monitor = match dir
            .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
        {
            Ok(m) => m,
            Err(e) => {
                error(&self.win, e);
                return;
            }
        };
        let weak = Rc::downgrade(self);
        monitor.connect_changed(move |_, file, to, event| {
            use gio::FileMonitorEvent::*;
            let incoming = match event {
                ChangesDoneHint | MovedIn => Some(file),
                Renamed => to,
                _ => None,
            };
            let Some(path) = incoming.and_then(|f| f.path()) else {
                return;
            };
            if path
                .extension()
                .is_none_or(|x| !x.eq_ignore_ascii_case("torrent"))
                || path.is_symlink()
            {
                return;
            }
            let Some(a) = weak.upgrade() else { return };
            let s = a.session.clone();
            let dest = a.cfg.borrow().folder.clone();
            let app = a.clone();
            work(
                &a.win,
                async move {
                    let r = inspect(s.clone(), path.display().to_string()).await?;
                    if s.get(r.info_hash.into()).is_some() {
                        return Ok(None);
                    }
                    let count = r.info.iter_file_details().count();
                    let dest = default_destination(dest, &r);
                    add(s, Arc::new(r), dest, (0..count).collect(), true, false)
                        .await
                        .map(Some)
                },
                move |h| {
                    if let Some(h) = h {
                        app.change(|c| c.queue.push(h.info_hash().as_string()));
                        app.notify("Added from watched folder");
                        app.refresh(true);
                    }
                },
            );
        });
        self.monitor.replace(Some(monitor));
    }
    fn change(&self, f: impl FnOnce(&mut Config)) -> bool {
        let mut cfg = self.cfg.borrow().clone();
        f(&mut cfg);
        if let Err(e) = cfg.save() {
            error(&self.win, e);
            return false;
        }
        self.cfg.replace(cfg);
        true
    }
    fn paste_transfer(self: &Ui) {
        let app = self.clone();
        glib::spawn_future_local(async move {
            if let Ok(Some(text)) = WidgetExt::clipboard(&app.win).read_text_future().await {
                app.add_dialog(text.to_string());
            }
        });
    }
    fn toggle(self: &Ui, h: Job) {
        let key = h.info_hash().as_string();
        if self.cfg.borrow().queue.contains(&key) {
            if self.change(|c| c.queue.retain(|k| k != &key)) {
                self.notify("Removed from queue");
                self.refresh(true);
            }
            return;
        }
        let s = self.session.clone();
        let a = self.clone();
        work(
            &self.win,
            async move {
                if can_resume(&h) {
                    s.unpause(&h).await
                } else {
                    s.pause(&h).await
                }
            },
            move |_| a.refresh(true),
        );
    }
}
fn build(win: &gtk::ApplicationWindow, s: Arc<Session>, cfg: Config) -> Ui {
    let header = gtk::HeaderBar::new();
    header.set_height_request(56);
    let logo = gtk::Image::from_paintable(Some(
        &gdk::Texture::from_bytes(&glib::Bytes::from_static(include_bytes!(
            "../share/flow.svg"
        )))
        .unwrap(),
    ));
    logo.set_pixel_size(30);
    header.pack_start(&logo);
    let brand = label("Flow", "brand");
    header.pack_start(&brand);
    header.set_decoration_layout(Some(":close"));
    brand.set_visible(false);
    header.set_title_widget(Some(&label("", "")));
    win.set_titlebar(Some(&header));
    let outer = panel(true, 18);
    pad(&outer, 20);
    let viewport = gtk::ScrolledWindow::builder().child(&outer).build();
    let shell = gtk::Overlay::new();
    shell.set_child(Some(&viewport));
    win.set_child(Some(&shell));
    let cards = panel(false, 12);
    cards.set_vexpand(false);
    cards.set_homogeneous(true);
    outer.append(&cards);
    let rates = panel(false, 12);
    let summary = panel(false, 12);
    cards.append(&rates);
    cards.append(&summary);
    rates.set_homogeneous(true);
    summary.set_homogeneous(true);
    let mut gauges = vec![];
    let (mut metrics, mut notes, mut graphs) = (vec![], vec![], vec![]);
    for (i, title) in ["↓   Download", "↑   Upload", "Queue", "Data on disk"]
        .iter()
        .enumerate()
    {
        let card = panel(true, 8);
        card.add_css_class("card");
        flex(&card);
        let heading = panel(false, 6);
        let t = label(
            title,
            match i {
                0 => "mint",
                1 => "coral",
                _ => "",
            },
        );
        flex(&t);
        heading.append(&t);
        let n = label("", "dim");
        n.set_ellipsize(gtk::pango::EllipsizeMode::End);
        n.set_has_tooltip(true);
        n.connect_query_tooltip(|note, _, _, _, tip| {
            if note.layout().is_ellipsized() {
                tip.set_text(Some(&note.label()));
                return true;
            }
            false
        });
        if i < 2 {
            heading.append(&n)
        }
        card.append(&heading);
        let m = label("", "metric");
        card.append(&m);
        if i < 2 {
            let g = History::new(i == 0);
            card.append(&g.widget);
            graphs.push(g);
        } else {
            let gauge = Meter::new();
            gauge.widget.add_css_class("summary");
            card.append(&gauge.widget);
            gauges.push(gauge);
            n.set_valign(gtk::Align::End);
            n.set_vexpand(true);
            card.append(&n)
        }
        metrics.push(m);
        notes.push(n);
        if i < 2 {
            rates.append(&card)
        } else {
            summary.append(&card)
        }
    }
    let tools = panel(false, 5);
    outer.append(&tools);
    let tabs = panel(false, 3);
    tools.append(&tabs);
    let controls = panel(false, 6);
    tools.append(&controls);
    let choices = ["All", "Active", "Paused", "Complete", "Queued"];
    let picker = gtk::DropDown::from_strings(&choices);
    let filters = panel(false, 5);
    filters.append(&picker);
    let search = panel(false, 6);
    flex(&search);
    controls.append(&search);
    controls.append(&filters);
    let query = gtk::SearchEntry::new();
    query.set_placeholder_text(Some("Search transfers"));
    query.set_tooltip_text(Some("Search by name, tag or hash  Ctrl+F"));
    flex(&query);
    let sort = gtk::DropDown::from_strings(&["Newest", "Name", "Size", "Speed"]);
    let dropdown_width = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
    dropdown_width.add_widget(&sort);
    dropdown_width.add_widget(&picker);
    sort.set_tooltip_text(Some("Sort transfers"));
    picker.set_tooltip_text(Some("Filter by status"));
    let list = panel(true, 0);
    list.set_valign(gtk::Align::Start);
    let table = panel(true, 0);
    table.add_css_class("table");
    table.set_overflow(gtk::Overflow::Hidden);
    let body = panel(true, 0);
    let lookups = panel(true, 0);
    body.append(&lookups);
    body.append(&list);
    let transfers = scroll(&body);
    transfers.set_min_content_height(190);
    table.append(&transfers);
    let empty = panel(true, 12);
    empty.set_vexpand(true);
    empty.set_valign(gtk::Align::Center);
    empty.set_halign(gtk::Align::Center);
    let art = gtk::Image::from_paintable(logo.paintable().as_ref());
    art.set_pixel_size(58);
    empty.append(&art);
    let title = label("", "title");
    title.set_xalign(0.5);
    title.set_wrap(true);
    title.set_justify(gtk::Justification::Center);
    empty.append(&title);
    let hint = label("", "dim");
    hint.set_wrap(true);
    hint.set_justify(gtk::Justification::Center);
    pad(&hint, 4);
    empty.append(&hint);
    let open = Button::new();
    open.set_halign(gtk::Align::Center);
    empty.append(&open);
    let overlay = gtk::Overlay::new();
    overlay.set_vexpand(true);
    overlay.set_child(Some(&table));
    overlay.add_overlay(&empty);
    let message = label("", "toast");
    message.set_wrap(true);
    message.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    message.set_justify(gtk::Justification::Center);
    let toast = gtk::Revealer::builder()
        .child(&message)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::End)
        .margin_bottom(14)
        .transition_type(gtk::RevealerTransitionType::SlideUp)
        .transition_duration(180)
        .build();
    overlay.add_overlay(&toast);
    toast.set_can_target(false);
    outer.append(&overlay);
    let bottom = panel(false, 8);
    let footer = label("", "dim");
    footer.set_tooltip_text(Some("Connected peers count active transfers only. DHT shows responsive nodes / known nodes, not peers for a particular file."));
    flex(&footer);
    bottom.append(&footer);
    outer.append(&bottom);
    let bulk = panel(false, 6);
    bottom.append(&bulk);
    footer.set_wrap(true);
    let a = Rc::new(App {
        win: win.clone(),
        nodes: Cell::new(responsive_nodes(&s)),
        session: s,
        lan_enabled: cfg.lan,
        lookups,
        transfers: transfers.clone(),
        pending: Default::default(),
        cfg: RefCell::new(cfg),
        filter: Cell::new(0),
        sort: sort.clone(),
        query: query.clone(),
        list,
        empty: empty.clone(),
        empty_title: title,
        empty_hint: hint.clone(),
        empty_action: open.clone(),
        bulk: bulk.clone(),
        rows: Default::default(),
        selected: Cell::new(None),
        metrics,
        notes,
        graphs,
        gauges,
        toast,
        message,
        notice: Cell::new(0),
        footer,
        monitor: Default::default(),
        busy: Cell::new(false),
    });
    let first = gtk::ToggleButton::with_label("All");
    let mut tab_buttons = Vec::with_capacity(choices.len());
    for (i, text) in choices.iter().enumerate() {
        let b = if i == 0 {
            first.clone()
        } else {
            let b = gtk::ToggleButton::with_label(text);
            b.set_group(Some(&first));
            b
        };
        b.add_css_class("tab");
        let a = a.clone();
        let picker = picker.clone();
        b.connect_toggled(move |b| {
            if b.is_active() {
                a.filter.set(i);
                fade(&a.list);
                picker.set_selected(i as u32);
                a.refresh(false)
            }
        });
        tabs.append(&b);
        tab_buttons.push(b.downgrade());
    }
    first.set_active(true);
    picker.connect_selected_notify(move |p| {
        if let Some(b) = tab_buttons[p.selected() as usize].upgrade() {
            b.set_active(true);
        }
    });
    search.append(&query);
    filters.append(&sort);
    let app = a.clone();
    query.connect_search_changed(move |_| app.refresh(false));
    let app = a.clone();
    query.connect_activate(move |_| {
        // Enter may precede the delayed search-changed signal.
        app.refresh(false);
        app.focus_row(None, true);
    });
    let app = a.clone();
    query.connect_stop_search(move |entry| {
        entry.set_text("");
        app.refresh(false);
        let selected = app
            .selected
            .get()
            .and_then(|id| app.rows.borrow().get(&id).map(|row| row.base.clone()));
        if let Some(row) = selected {
            row.grab_focus();
        } else {
            GtkWindowExt::set_focus(&app.win, gtk::Widget::NONE);
        }
    });
    let app = a.clone();
    sort.connect_selected_notify(move |_| app.refresh(false));
    let app = a.clone();
    let plus = button("＋  Add", move || app.add_dialog(String::new()));
    plus.add_css_class("accent");
    plus.set_tooltip_text(Some("Add transfer  Ctrl+N"));
    filters.append(&plus);
    let app = a.clone();
    open.connect_clicked(move |_| {
        if app.rows.borrow().is_empty() {
            app.pick_file();
        } else {
            app.query.set_text("");
            first.set_active(true);
            app.refresh(false);
            app.focus_row(None, true);
        }
    });
    let shortcuts = panel(false, 6);
    // Let the header shrink past the desktop buttons' minimum width in a
    // single resize. The allocation below swaps them for the compact menu.
    let toolbar = gtk::ScrolledWindow::builder()
        .child(&shortcuts)
        .hscrollbar_policy(gtk::PolicyType::External)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_width(true)
        .kinetic_scrolling(false)
        .build();
    header.pack_end(&toolbar);
    let menu = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .tooltip_text("Flow menu")
        .build();
    menu.set_valign(gtk::Align::Center);
    let popover = gtk::Popover::new();
    let options = panel(true, 4);
    popover.set_child(Some(&options));
    menu.set_popover(Some(&popover));
    header.pack_end(&menu);
    for (name, tip, key, run) in [
        (
            "document-open-symbolic",
            "Open torrent",
            "Ctrl+O",
            App::pick_file as fn(&Ui),
        ),
        ("document-new-symbolic", "Create torrent", "", App::creator),
        ("emblem-system-symbolic", "Settings", "", App::preferences),
    ] {
        let app = a.clone();
        let tooltip = format!("{tip}  {key}");
        shortcuts.append(&icon(name, tooltip.trim_end(), move || run(&app)));
        let app = a.clone();
        options.append(&menu_item(&popover, name, tip, key, move || run(&app)));
    }
    toolbar.set_visible(false);
    for (name, pause) in [("Resume all", false), ("Pause all", true)] {
        let app = a.clone();
        let b = button(name, move || {
            if !app.change(|c| c.queue.clear()) {
                return;
            }
            let s = app.session.clone();
            let done = app.clone();
            work(
                &app.win,
                async move {
                    let mut first_error = None;
                    for h in jobs(&s) {
                        if pause == can_resume(&h) {
                            continue;
                        }
                        let result = if pause {
                            s.pause(&h).await
                        } else {
                            s.unpause(&h).await
                        };
                        if let Err(e) = result {
                            first_error.get_or_insert(e);
                        }
                    }
                    first_error.map_or(Ok(()), Err)
                },
                move |_| done.refresh(true),
            )
        });
        b.add_css_class("flat");
        bulk.append(&b);
    }
    let app = a.clone();
    let resize = gtk::DrawingArea::new();
    let last_width = Cell::new(0);
    resize.set_can_target(false);
    shell.add_overlay(&resize);
    resize.connect_resize(move |_, width, height| {
        let narrow = width < 610;
        let condensed = width < 480;
        toolbar.set_visible(!condensed);
        menu.set_visible(condensed);
        brand.set_visible(width > 235);
        logo.set_visible(width > 200);
        header.set_decoration_layout(if condensed { Some(":close") } else { None });
        let tiny = width < 380;
        let short = height < 425 || (width < 760 && height < 550);
        let orientation = |stack| if stack { Vertical } else { Horizontal };
        pad(&outer, if narrow { 10 } else { 20 });
        outer.set_spacing(if tiny && short {
            6
        } else if width < 980 || short {
            10
        } else {
            18
        });
        cards.set_orientation(orientation(width < 760));
        cards.set_spacing(if narrow { 8 } else { 12 });
        for group in [&rates, &summary] {
            group.set_orientation(orientation(width < 270));
            group.set_spacing(if narrow { 8 } else { 12 });
        }
        if width < 980 || short {
            outer.add_css_class("compact")
        } else {
            outer.remove_css_class("compact")
        }
        if tiny {
            outer.add_css_class("tiny")
        } else {
            outer.remove_css_class("tiny")
        }
        for n in app.notes.iter().take(2) {
            n.set_visible((560..760).contains(&width) || width >= 1030)
        }
        for g in &app.graphs {
            g.widget.set_visible(height > 430);
            g.widget
                .set_content_height(if width < 980 || short { 22 } else { 44 });
        }
        summary.set_visible(!short);
        for n in app.notes.iter().skip(2) {
            n.set_visible(width >= 385);
        }
        cards.set_visible(height >= 270 && (width >= 310 || height >= 610));
        transfers.set_min_content_height(if height < 460 { 105 } else { 190 });
        if height < 410 {
            outer.add_css_class("shallow")
        } else {
            outer.remove_css_class("shallow")
        }
        art.set_visible(height >= 460);
        hint.set_visible(height >= 460);

        controls.set_orientation(orientation(width < 570));
        tabs.set_visible(width >= 860);
        picker.set_visible(width < 860);
        filters.set_orientation(orientation(width < 270));
        filters.set_homogeneous((320..570).contains(&width));
        picker.set_hexpand(width < 320);
        sort.set_hexpand(width < 320);
        let compact_add = (270..320).contains(&width);
        if compact_add && plus.icon_name().is_none() {
            plus.set_icon_name("list-add-symbolic");
        } else if !compact_add && plus.icon_name().is_some() {
            plus.set_label("＋  Add");
        }
        bottom.set_orientation(orientation(width < 710));
        bulk.set_homogeneous(width < 710);
        let mut next = app.lookups.first_child();
        while let Some(row) = next {
            next = row.next_sibling();
            if let Some(row) = row.downcast_ref::<Panel>() {
                discovery::adapt_lookup(row, width);
            }
        }
        let old = last_width.replace(width);
        if old != width {
            for row in app.rows.borrow().values() {
                row.adapt(width)
            }
        }
        // Only the footer and row subtitles depend on width during refresh.
        if (old < 530) != (width < 530) || transfers::brief(old) != transfers::brief(width) {
            let app = app.clone();
            glib::idle_add_local_once(move || app.refresh(false));
        }
    });
    let keys = gtk::EventControllerKey::new();
    let app = a.clone();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(move |_, k, _, mods| app.dashboard_key(k, mods));
    win.add_controller(keys);
    let drop = gtk::DropTarget::new(gio::File::static_type(), gdk::DragAction::COPY);
    let app = a.clone();
    drop.connect_drop(move |_, v, _, _| {
        if let Ok(f) = v.get::<gio::File>()
            && let Some(p) = f.path()
        {
            app.add_dialog(p.display().to_string());
            return true;
        }
        false
    });
    win.add_controller(drop);
    let weak = Rc::downgrade(&a);
    let mut rates = Rates::default();
    let mut last = [u64::MAX; 2];
    let mut sample = move || {
        let Some(app) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        let counters = app.session.stats_snapshot().counters;
        let now = std::time::Instant::now();
        let speeds = rates.sample(now, [counters.fetched_bytes, counters.uploaded_bytes]);
        for (i, speed) in speeds.into_iter().enumerate() {
            if last[i] != speed {
                app.metrics[i].set_label(&format!("{}/s", size(speed)));
                last[i] = speed;
            }
            app.graphs[i].push(now, speed);
        }
        glib::ControlFlow::Continue
    };
    let _ = sample();
    glib::timeout_add_local(RATE_INTERVAL, sample);
    let weak = Rc::downgrade(&a);
    glib::timeout_add_seconds_local(1, move || {
        let Some(app) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if app.cfg.borrow().scheduled {
            app.apply_limits()
        }
        app.nodes.set(responsive_nodes(&app.session));
        app.refresh(true);
        glib::ControlFlow::Continue
    });
    win.present();
    a.monitor();
    if !a.cfg.borrow().queue.is_empty() {
        let app = a.clone();
        glib::idle_add_local_once(move || app.refresh(true));
    }
    a
}
fn main() -> Result<()> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    match args.first().map(String::as_str) {
        Some("--version") => {
            println!("Flow {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some("--help") => {
            println!(
                "flow [FILE.torrent | MAGNET | URL]…\nflow create SOURCE OUTPUT.torrent [TRACKER…]"
            );
            return Ok(());
        }
        _ => {}
    }
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()?;
    if args.first().is_some_and(|cmd| cmd == "create") {
        anyhow::ensure!(
            args.len() >= 3,
            "flow create SOURCE OUTPUT.torrent [TRACKER…]"
        );
        return rt.block_on(create(
            args[1].clone().into(),
            args[2].clone().into(),
            args[3..].to_vec(),
        ));
    }
    let _enter = rt.enter();
    let _ = librqbit::try_increase_nofile_limit();
    glib::set_application_name("Flow");
    let app = gtk::Application::builder()
        .application_id("io.flowtorrent.Flow")
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    let current: Rc<RefCell<Option<Ui>>> = Default::default();
    let state = current.clone();
    app.connect_startup(move |app| {
        let css = gtk::CssProvider::new();
        css.load_from_string(include_str!("style.css"));
        gtk::style_context_add_provider_for_display(
            &gdk::Display::default().unwrap(),
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        let win = gtk::ApplicationWindow::builder()
            .application(app)
            .title("Flow")
            .default_width(1140)
            .default_height(740)
            .build();
        let init = || -> Result<Ui> {
            let cfg = Config::load()?;
            let s = tokio::runtime::Handle::current().block_on(cfg.start())?;
            Ok(build(&win, s, cfg))
        };
        match init() {
            Ok(ui) => {
                state.replace(Some(ui));
            }
            Err(e) => {
                win.set_child(Some(&label(
                    &format!("Could not start Flow\n{e:#}"),
                    "danger",
                )));
                win.present();
            }
        }
    });
    let state = current.clone();
    app.connect_command_line(move |_, cmd| {
        if let Some(a) = state.borrow().as_ref() {
            a.win.present();
            for arg in cmd.arguments().iter().skip(1) {
                let t = arg.to_string_lossy();
                let src =
                    if is_magnet(t.trim()) || t.starts_with("http://") || t.starts_with("https://")
                    {
                        t.into_owned()
                    } else {
                        cmd.create_file_for_arg(arg)
                            .path()
                            .unwrap_or_default()
                            .display()
                            .to_string()
                    };
                if is_magnet(src.trim()) {
                    if let Err(e) = a.lookup(src.trim().to_owned(), true) {
                        error(&a.win, e);
                    }
                } else {
                    a.add_dialog(src);
                }
            }
        }
        glib::ExitCode::SUCCESS
    });
    app.run();
    if let Some(a) = current.borrow().as_ref() {
        rt.block_on(a.session.stop())
    }
    rt.shutdown_timeout(Duration::from_secs(3));
    Ok(())
}

#[cfg(test)]
mod gui_test;
