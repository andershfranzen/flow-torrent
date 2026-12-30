mod appearance;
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
    b.update_property(&[gtk::accessible::Property::Label(tip)]);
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
struct QueueStart {
    job: Job,
    // A user action has removed the entry and now owns its final state.
    pause_requested: Option<bool>,
}

fn can_resume(job: &Job) -> bool {
    job.is_paused() || job.with_state(|s| matches!(s, librqbit::ManagedTorrentState::Error(_)))
}

struct App {
    win: gtk::ApplicationWindow,
    session: UiSession,
    cfg: RefCell<Config>,
    filter: gtk::DropDown,
    filter_counts: [Label; FILTERS.len()],
    content_width: Cell<i32>,
    query: gtk::SearchEntry,
    sort: gtk::DropDown,
    list: Panel,
    list_transition: ListTransition,
    lookups: Panel,
    transfers: gtk::ScrolledWindow,
    pending: RefCell<std::collections::HashSet<String>>,
    transfer_counts: Cell<transfers::TransferCounts>,
    lan_enabled: bool,
    nodes: Cell<Option<(usize, usize)>>,
    empty: EmptyState,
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
    starting: RefCell<Option<QueueStart>>,
}
impl App {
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
            let s = a.session.for_task();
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
        let queued = self.cfg.borrow().queue.contains(&key);
        if queued && !self.change(|c| c.queue.retain(|k| k != &key)) {
            return;
        }
        // While unpause is running, the engine can lag behind the last click.
        if let Some(start) = self.starting.borrow_mut().as_mut()
            && Arc::ptr_eq(&start.job, &h)
        {
            start.pause_requested = Some(queued || !start.pause_requested.unwrap_or(false));
            if !queued {
                return;
            }
        }
        if queued {
            self.notify("Removed from queue");
            self.refresh(false);
            return;
        }
        let s = self.session.for_task();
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
const SIDEBAR_WIDTH: i32 = 216;
const FILTERS: [(&str, &str); 5] = [
    ("All", "view-list-symbolic"),
    ("Active", "network-transmit-receive-symbolic"),
    ("Paused", "media-playback-pause-symbolic"),
    ("Complete", "object-select-symbolic"),
    ("Queued", "document-open-recent-symbolic"),
];

// The compact picker owns the selection in both layouts.
fn status_filters(a: &Ui, tabs: &Panel) {
    let first = gtk::ToggleButton::new();
    let mut tab_buttons = Vec::with_capacity(FILTERS.len());
    for (i, (text, symbol)) in FILTERS.iter().enumerate() {
        let b = if i == 0 {
            first.clone()
        } else {
            let b = gtk::ToggleButton::new();
            b.set_group(Some(&first));
            b
        };
        let line = panel(false, 12);
        line.append(&gtk::Image::from_icon_name(symbol));
        let name = label(if i == 0 { "All transfers" } else { text }, "");
        flex(&name);
        line.append(&name);
        line.append(&a.filter_counts[i]);
        b.set_child(Some(&line));
        b.add_css_class("flat");
        b.add_css_class("tab");
        let picker = a.filter.clone();
        b.connect_toggled(move |b| {
            if b.is_active() {
                picker.set_selected(i as u32);
            }
        });
        tabs.append(&b);
        tab_buttons.push(b.downgrade());
    }
    first.set_active(true);
    a.filter.connect_selected_notify(move |p| {
        if let Some(b) = tab_buttons[p.selected() as usize].upgrade() {
            b.set_active(true);
        }
    });
}

fn build(win: &gtk::ApplicationWindow, s: Arc<Session>, cfg: Config) -> Ui {
    win.add_css_class("flow");
    win.set_icon_name(Some("flow"));
    let titlebar = panel(false, 0);
    let brand = label("Flow", "heading");
    brand.set_xalign(0.5);
    brand.set_width_request(SIDEBAR_WIDTH);
    brand.add_css_class("transfer-sidebar");
    let brand = slide(&brand);
    titlebar.append(&brand);
    let header = gtk::HeaderBar::new();
    flex(&header);
    let title = gtk::Stack::builder()
        .hhomogeneous(false)
        .transition_type(gtk::StackTransitionType::Crossfade)
        .build();
    for name in ["Flow", "Transfers"] {
        let text = label(name, "heading");
        text.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        title.add_named(&text, Some(name));
    }
    header.set_title_widget(Some(&title));
    header.set_decoration_layout(Some(":close"));
    let sidebar_toggle = Button::from_icon_name("sidebar-show-symbolic");
    sidebar_toggle.add_css_class("flat");
    sidebar_toggle.set_tooltip_text(Some("Toggle sidebar   F9"));
    sidebar_toggle.update_property(&[gtk::accessible::Property::Label("Toggle sidebar")]);
    header.pack_start(&sidebar_toggle);
    titlebar.append(&header);
    // Keep the previous layout's minimum width from constraining the next
    // allocation when the compositor tiles a wide window into a narrow one.
    let chrome = gtk::ScrolledWindow::builder()
        .child(&titlebar)
        .min_content_width(240)
        .hscrollbar_policy(gtk::PolicyType::External)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .build();
    win.set_titlebar(Some(&chrome));

    let split = panel(false, 0);
    let tabs = panel(true, 4);
    tabs.add_css_class("navigation");
    let sidebar = scroll(&tabs);
    sidebar.add_css_class("transfer-sidebar");
    sidebar.set_hexpand(false);
    sidebar.set_width_request(SIDEBAR_WIDTH);
    let sidebar = slide(&sidebar);
    split.append(&sidebar);
    let outer = panel(true, 16);
    flex(&outer);
    split.append(&outer);
    let viewport = gtk::ScrolledWindow::builder().child(&split).build();
    let shell = gtk::Overlay::new();
    shell.set_child(Some(&viewport));
    win.set_child(Some(&shell));
    let cards = panel(false, 12);
    cards.set_homogeneous(true);
    outer.append(&cards);
    let rates = panel(false, 12);
    let summary = panel(false, 12);
    summary.add_css_class("summary");
    cards.append(&rates);
    cards.append(&summary);
    rates.set_homogeneous(true);
    summary.set_homogeneous(true);
    let mut gauges = vec![];
    let mut rate_notes = vec![];
    let (mut metrics, mut notes, mut graphs) = (vec![], vec![], vec![]);
    let queue_title = label("Download queue", "heading");
    for (i, (t, symbol, color)) in [
        (
            label("Download", "heading"),
            "folder-download-symbolic",
            "download",
        ),
        (
            label("Upload", "heading"),
            "folder-download-symbolic",
            "seed",
        ),
        (queue_title.clone(), "document-open-recent-symbolic", "dim"),
        (
            label("Data on disk", "heading"),
            "drive-harddisk-symbolic",
            "dim",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let card = panel(true, 5);
        card.add_css_class("card");
        flex(&card);
        let heading = panel(false, 6);
        let image = gtk::Image::from_icon_name(symbol);
        image.add_css_class(color);
        heading.append(&image);
        t.set_ellipsize(gtk::pango::EllipsizeMode::End);
        flex(&t);
        let n = label("", "dim");
        let m = label("", "metric");
        m.set_ellipsize(gtk::pango::EllipsizeMode::End);
        n.set_ellipsize(gtk::pango::EllipsizeMode::End);
        heading.append(&t);
        n.set_has_tooltip(true);
        n.connect_query_tooltip(|note, _, _, _, tip| {
            if note.layout().is_ellipsized() {
                tip.set_text(Some(&note.label()));
                return true;
            }
            false
        });
        if i < 2 {
            let note = slide(&n);
            note.set_transition_type(gtk::RevealerTransitionType::SlideLeft);
            heading.append(&note);
            rate_notes.push(note);
        }
        card.append(&heading);
        card.append(&m);
        if i < 2 {
            let g = History::new(i == 0);
            card.append(&g.widget);
            graphs.push(g);
            rates.append(&card);
        } else {
            let gauge = Meter::new();
            card.append(&gauge.widget);
            gauges.push(gauge);
            card.append(&n);
            summary.append(&card);
        }
        metrics.push(m);
        notes.push(n);
    }
    let controls = panel(false, 8);
    controls.add_css_class("transfer-controls");
    outer.append(&controls);
    let query = gtk::SearchEntry::new();
    query.set_placeholder_text(Some("Search transfers"));
    query.set_tooltip_text(Some("Search by name, tag or hash   Ctrl+F"));
    flex(&query);
    controls.append(&query);
    let filters = panel(false, 0);
    controls.append(&filters);
    let picker = gtk::DropDown::from_strings(&FILTERS.map(|(name, _)| name));
    let status_menu = slide(&picker);
    filters.append(&status_menu);
    let sort = gtk::DropDown::from_strings(&["Newest", "Name", "Size", "Speed"]);
    filters.append(&sort);
    sort.set_tooltip_text(Some("Sort transfers"));
    picker.set_tooltip_text(Some("Filter by status"));

    let list = panel(true, 0);
    list.set_accessible_role(gtk::AccessibleRole::List);
    list.set_valign(gtk::Align::Start);
    let body = panel(true, 0);
    let lookups = panel(true, 0);
    body.append(&lookups);
    body.append(&list);
    let transfers = scroll(&body);
    transfers.set_min_content_height(190);
    transfers.add_css_class("table");
    let empty = EmptyState::new();
    body.append(&empty.widget);
    let overlay = gtk::Overlay::new();
    overlay.set_vexpand(true);
    overlay.set_child(Some(&transfers));
    let list_transition = ListTransition::new(&overlay, &transfers);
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
        session: UiSession::new(s, cfg.upnp),
        lan_enabled: cfg.lan,
        lookups,
        transfers: transfers.clone(),
        pending: Default::default(),
        transfer_counts: Default::default(),
        cfg: RefCell::new(cfg),
        filter: picker.clone(),
        filter_counts: FILTERS.map(|_| label("", "dim")),
        content_width: Cell::new(0),
        sort: sort.clone(),
        query: query.clone(),
        list,
        list_transition,
        empty,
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
        starting: RefCell::new(None),
    });
    status_filters(&a, &tabs);
    let weak = Rc::downgrade(&a);
    transfers
        .vadjustment()
        .connect_page_size_notify(move |adj| {
            if let Some(app) = weak.upgrade() {
                app.empty.adapt(adj.page_size() as i32);
            }
        });
    let app = a.clone();
    let update_results = move || {
        app.list_transition.begin();
        app.refresh(false);
    };
    for dropdown in [&picker, &sort] {
        let update = update_results.clone();
        dropdown.connect_selected_notify(move |_| update());
    }
    query.connect_search_changed(move |_| update_results());
    let plus = Button::from_icon_name("list-add-symbolic");
    plus.add_css_class("suggested-action");
    plus.set_tooltip_text(Some("Add transfer   Ctrl+N"));
    plus.update_property(&[gtk::accessible::Property::Label("Add transfer")]);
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
    plus.connect_clicked(move |_| app.add_dialog(String::new()));
    plus.add_css_class("accent");
    plus.set_valign(gtk::Align::Center);
    header.pack_start(&plus);
    let app = a.clone();
    a.empty.action.connect_clicked(move |_| {
        if app.rows.borrow().is_empty() {
            app.pick_file();
        } else {
            app.query.set_text("");
            app.filter.set_selected(0);
            app.refresh(false);
            app.focus_row(None, true);
        }
    });
    let shortcuts = panel(false, 2);
    header.pack_end(&shortcuts);
    let menu = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .tooltip_text("Flow menu")
        .has_frame(false)
        .build();
    menu.set_valign(gtk::Align::Center);
    let popover = gtk::Popover::new();
    popover.set_has_arrow(false);
    let options = panel(true, 2);
    popover.set_child(Some(&options));
    menu.set_popover(Some(&popover));
    header.pack_end(&menu);
    let open = panel(false, 0);
    header.pack_start(&open);
    for (group, name, tip, key, run) in [
        (
            &open,
            "document-open-symbolic",
            "Open torrent",
            "Ctrl+O",
            App::pick_file as fn(&Ui),
        ),
        (
            &shortcuts,
            "document-new-symbolic",
            "Create torrent",
            "",
            App::creator,
        ),
        (
            &shortcuts,
            "emblem-system-symbolic",
            "Settings",
            "",
            App::preferences,
        ),
    ] {
        let app = a.clone();
        let tooltip = format!("{tip}   {key}");
        group.append(&icon(name, tooltip.trim_end(), move || run(&app)));
        let app = a.clone();
        options.append(&menu_item(&popover, name, tip, key, move || run(&app)));
    }
    shortcuts.set_visible(false);
    open.set_visible(false);
    for (name, pause) in [("Resume all", false), ("Pause all", true)] {
        let app = a.clone();
        let b = button(name, move || {
            if !app.change(|c| c.queue.clear()) {
                return;
            }
            let starting = app.starting.borrow_mut().as_mut().map(|start| {
                start.pause_requested = Some(pause);
                start.job.clone()
            });
            // The dispatcher applies the request to its in-flight job.
            // Exclude that handle from the snapshot for this bulk command.
            let jobs = move |session: &Session| {
                let mut handles = engine::jobs(session);
                if let Some(job) = starting {
                    handles.retain(|h| !Arc::ptr_eq(h, &job));
                }
                handles
            };
            let s = app.session.for_task();
            let done = app.clone();
            work(
                &app.win,
                async move {
                    let handles = jobs(&s);
                    s.set_paused_many(&handles, pause).await
                },
                move |_| done.refresh(true),
            )
        });
        b.add_css_class("flat");
        bulk.append(&b);
    }
    let app = a.clone();
    let resize = gtk::DrawingArea::new();
    resize.set_can_target(false);
    shell.add_overlay(&resize);
    let toggle = sidebar_toggle.clone();
    let layout = Rc::new(move |width: i32, height: i32, animate: bool| {
        let wide = width >= 980;
        let expanded = wide && app.cfg.borrow().sidebar;
        toggle.set_visible(wide);
        toggle.update_state(&[gtk::accessible::State::Expanded(Some(expanded))]);
        let condensed = width < 510;
        shortcuts.set_visible(!condensed);
        open.set_visible(!condensed);
        menu.set_visible(condensed);
        // Only animate intentional toggles. Tiling and first layout are immediate.
        app.list_transition.finish();
        let duration = if animate { 190 } else { 0 };
        for (panel, show) in [
            (&brand, expanded),
            (&sidebar, expanded),
            (&status_menu, !expanded),
        ] {
            panel.set_transition_duration(duration);
            panel.set_reveal_child(show);
        }
        title.set_transition_duration(duration);
        title.set_visible_child_name(if expanded { "Transfers" } else { "Flow" });
        header.set_decoration_layout(if condensed { Some(":close") } else { None });
        let width = if expanded {
            width - SIDEBAR_WIDTH
        } else {
            width
        };
        let old = app.content_width.replace(width);
        let narrow = width < 610;
        let stacked = width < 740;
        let short = height < 455 || (stacked && height < 575);
        let orientation = |stack| if stack { Vertical } else { Horizontal };
        let compact = narrow || short || (stacked && height < 660);
        let inset = if narrow { 12 } else { 20 };
        pad(&outer, inset);
        outer.set_margin_top(if compact { 8 } else { 16 });
        outer.set_margin_bottom(if compact { 8 } else { 12 });
        outer.set_spacing(if compact { 8 } else { 16 });
        if compact {
            outer.add_css_class("compact");
        } else {
            outer.remove_css_class("compact");
        }
        if width < 380 {
            outer.add_css_class("tiny");
        } else {
            outer.remove_css_class("tiny");
        }
        // Keep the four metrics together, independent of sidebar visibility.
        let gap = if compact { 8 } else { 12 };
        cards.set_orientation(orientation(stacked));
        cards.set_spacing(gap);
        rates.set_spacing(gap);
        summary.set_spacing(gap);
        summary.set_visible(!stacked || height >= 420);
        let columns = if stacked { 2 } else { 4 };
        let cell_width = (width - 2 * inset - (columns - 1) * gap) / columns;
        queue_title.set_label(if cell_width < 180 {
            "Queue"
        } else {
            "Download queue"
        });
        let details = !stacked || height >= 520;
        for note in &rate_notes {
            note.set_transition_duration(duration);
            note.set_reveal_child(cell_width >= 245);
        }
        for g in &app.graphs {
            g.widget.set_visible(details);
            g.widget.set_content_height(if compact { 24 } else { 30 });
        }
        for n in app.notes.iter().skip(2) {
            n.set_visible(details && cell_width >= 165);
        }
        cards.set_visible(height >= 300 && width >= 310);
        transfers.set_min_content_height(if short { 105 } else { 190 });
        controls.set_orientation(orientation(width < 530));
        filters.set_homogeneous(width < 530);
        filters.set_spacing(if width < 530 { 8 } else { 0 });
        picker.set_margin_end(if width < 530 { 0 } else { 8 });
        bottom.set_orientation(orientation(width < 710));
        bulk.set_homogeneous(width < 710);
        let mut next = app.lookups.first_child();
        while let Some(row) = next {
            next = row.next_sibling();
            if let Some(row) = row.downcast_ref::<Panel>() {
                discovery::adapt_lookup(row, width);
            }
        }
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
    // A manual toggle changes the available space without resizing the window.
    let relayout = Rc::downgrade(&layout);
    resize.connect_resize(move |_, width, height| layout(width, height, false));
    let frame = resize.downgrade();
    let app = Rc::downgrade(&a);
    sidebar_toggle.connect_clicked(move |_| {
        if let (Some(app), Some(frame), Some(layout)) =
            (app.upgrade(), frame.upgrade(), relayout.upgrade())
            && app.change(|cfg| cfg.sidebar = !cfg.sidebar)
        {
            layout(frame.width(), frame.height(), true);
        }
    });
    let keys = gtk::EventControllerKey::new();
    let app = a.clone();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(move |_, k, _, mods| {
        if k == gdk::Key::F9 && sidebar_toggle.is_visible() {
            sidebar_toggle.emit_clicked();
            glib::Propagation::Stop
        } else {
            app.dashboard_key(k, mods)
        }
    });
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
        app.refresh(true);
        glib::ControlFlow::Continue
    });
    a.refresh(false);
    // Keep Ctrl+V available for magnets until the user enters the search field.
    gtk::prelude::GtkWindowExt::set_focus(win, Some(&plus));
    win.present();
    a.monitor();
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
        appearance::install();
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
        rt.block_on(a.session.stop_for_exit())
    }
    rt.shutdown_timeout(Duration::from_secs(3));
    Ok(())
}

#[cfg(test)]
mod gui_test;
