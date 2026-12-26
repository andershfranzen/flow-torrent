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
struct App {
    win: gtk::ApplicationWindow,
    session: UiSession,
    cfg: RefCell<Config>,
    filter: Cell<usize>,
    query: gtk::SearchEntry,
    sort: gtk::DropDown,
    list: Panel,
    lookups: Panel,
    pending: RefCell<std::collections::HashSet<String>>,
    transfer_counts: Cell<transfers::TransferCounts>,
    lan_enabled: bool,
    nodes: Cell<Option<(usize, usize)>>,
    empty: Panel,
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
                        app.refresh(false);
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
                if h.is_paused() {
                    s.unpause(&h).await
                } else {
                    s.pause(&h).await
                }
            },
            move |_| a.refresh(false),
        );
    }
}
fn build(win: &gtk::ApplicationWindow, s: Arc<Session>, cfg: Config) -> Ui {
    let header = gtk::HeaderBar::new();
    header.set_height_request(56);
    // Minimal GTK installations may lack the SVG loader.
    let texture = gdk::Texture::from_bytes(&glib::Bytes::from_static(include_bytes!(
        "../share/flow.svg"
    )))
    .ok();
    let has_logo = texture.is_some();
    let logo = gtk::Image::from_paintable(texture.as_ref());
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
    query.set_placeholder_text(Some("Search name or tag"));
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
    let art = gtk::Image::from_paintable(texture.as_ref());
    art.set_pixel_size(58);
    empty.append(&art);
    let title = label("No transfers to show", "title");
    title.set_xalign(0.5);
    empty.append(&title);
    let hint = label(
        "Drop a torrent here or paste a magnet link with Ctrl+V",
        "dim",
    );
    hint.set_wrap(true);
    hint.set_justify(gtk::Justification::Center);
    pad(&hint, 4);
    empty.append(&hint);
    let overlay = gtk::Overlay::new();
    overlay.set_vexpand(true);
    overlay.set_child(Some(&table));
    overlay.add_overlay(&empty);
    let message = label("", "toast");
    let toast = gtk::Revealer::builder()
        .child(&message)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::End)
        .margin_bottom(14)
        .transition_type(gtk::RevealerTransitionType::SlideUp)
        .transition_duration(180)
        .build();
    overlay.add_overlay(&toast);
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
        pending: Default::default(),
        transfer_counts: Default::default(),
        cfg: RefCell::new(cfg),
        filter: Cell::new(0),
        sort: sort.clone(),
        query: query.clone(),
        list,
        empty: empty.clone(),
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
    sort.connect_selected_notify(move |_| app.refresh(false));
    let app = a.clone();
    let plus = button("＋  Add", move || app.add_dialog(String::new()));
    plus.add_css_class("accent");
    filters.append(&plus);
    let app = a.clone();
    let open = button("Open torrent file", move || app.pick_file());
    open.set_halign(gtk::Align::Center);
    empty.append(&open);
    let shortcuts = panel(false, 6);
    header.pack_end(&shortcuts);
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
    for (name, tip, run) in [
        (
            "document-open-symbolic",
            "Open torrent  Ctrl+O",
            App::pick_file as fn(&Ui),
        ),
        ("document-new-symbolic", "Create torrent", App::creator),
        ("emblem-system-symbolic", "Settings", App::preferences),
    ] {
        let app = a.clone();
        shortcuts.append(&icon(name, tip, move || run(&app)));
        let app = a.clone();
        options.append(&menu_item(&popover, name, tip, "", move || run(&app)));
    }
    shortcuts.set_visible(false);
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
            work(
                &app.win,
                async move {
                    let handles = jobs(&s);
                    s.set_paused_many(&handles, pause).await
                },
                |_| (),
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
        shortcuts.set_visible(!condensed);
        menu.set_visible(condensed);
        brand.set_visible(width > 235);
        logo.set_visible(has_logo && width > 200);
        header.set_decoration_layout(if condensed { Some(":close") } else { None });
        let tiny = width < 380;
        let short = height < 425 || (width < 760 && height < 550);
        let orientation = |stack| if stack { Vertical } else { Horizontal };
        pad(&outer, if narrow { 10 } else { 20 });
        outer.set_spacing(if width < 980 || short { 10 } else { 18 });
        cards.set_orientation(orientation(width < 760));
        cards.set_spacing(if narrow { 8 } else { 12 });
        for group in [&rates, &summary] {
            group.set_orientation(orientation(width < 310));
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
        art.set_visible(has_logo && height >= 460);
        hint.set_visible(height >= 460);

        controls.set_orientation(orientation(width < 570));
        tabs.set_visible(width >= 860);
        picker.set_visible(width < 860);
        filters.set_orientation(orientation(width < 320));
        filters.set_homogeneous(width < 570);
        bottom.set_orientation(orientation(width < 710));
        bulk.set_homogeneous(width < 710);
        let mut next = app.lookups.first_child();
        while let Some(row) = next {
            next = row.next_sibling();
            if let Some(row) = row.downcast_ref::<Panel>() {
                row.set_orientation(orientation(width < 660));
                if let Some(actions) = row.last_child().and_downcast::<Panel>() {
                    actions.set_orientation(orientation(width < 435));
                }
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
    keys.connect_key_pressed(move |_, k, _, mods| {
        if mods.contains(gdk::ModifierType::CONTROL_MASK) {
            match k {
                gdk::Key::o => app.pick_file(),
                gdk::Key::n => app.add_dialog(String::new()),
                gdk::Key::f => {
                    app.query.grab_focus();
                }
                gdk::Key::q => app.win.close(),
                gdk::Key::v => app.paste_transfer(),
                _ => return glib::Propagation::Proceed,
            }
        } else if let Some(h) = app.selected.get().and_then(|id| app.session.get(id.into())) {
            match k {
                gdk::Key::space => app.toggle(h),
                gdk::Key::Return => app.details(h),
                gdk::Key::Delete => app.remove(h),
                _ => return glib::Propagation::Proceed,
            }
        } else {
            return glib::Propagation::Proceed;
        }
        glib::Propagation::Stop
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
        rt.block_on(a.session.stop_for_exit())
    }
    rt.shutdown_timeout(Duration::from_secs(3));
    Ok(())
}

#[cfg(test)]
mod gui_test;
