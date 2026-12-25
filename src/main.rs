mod components;
use components::*;
mod dialogs;
mod discovery;
mod engine;
mod preferences;
use anyhow::Result;
use engine::*;
use gtk::{Box as Panel, Button, Label, Orientation::*, Window, gdk, gio, glib, prelude::*};
use librqbit::{Session, TorrentStatsState as State};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::Duration,
};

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
    let b = button("", action);
    b.set_icon_name(name);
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
struct App {
    win: gtk::ApplicationWindow,
    session: Arc<Session>,
    cfg: RefCell<Config>,
    filter: Cell<usize>,
    query: gtk::SearchEntry,
    sort: gtk::DropDown,
    list: Panel,
    lookups: Panel,
    pending: RefCell<std::collections::HashSet<String>>,
    lan_enabled: bool,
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
    finished: RefCell<HashMap<String, bool>>,
}
struct Row {
    identity: Panel,
    stats: Panel,
    progress: Panel,
    actions: Panel,
    base: Panel,
    name: Label,
    sub: Label,
    bar: Meter,
    percent: Label,
    status: Label,
    speed: Label,
    time: Label,
    toggle: Button,
    badge: StatusIcon,
}
impl Row {
    fn adapt(&self, width: i32) {
        let compact = width < 760;
        self.base
            .set_orientation(if compact { Vertical } else { Horizontal });
        self.base.set_spacing(if compact { 8 } else { 15 });
        self.progress.set_width_request(if compact {
            -1
        } else {
            (width * 28 / 100).clamp(170, 500)
        });
        self.progress.set_hexpand(compact);
        self.stats.set_spacing(if compact { 9 } else { 15 });
        self.badge.widget.set_visible(width >= 355);
        if compact && self.actions.parent().as_ref() != Some(self.identity.upcast_ref()) {
            self.base.remove(&self.actions);
            self.identity.append(&self.actions);
        } else if !compact && self.actions.parent().as_ref() != Some(self.base.upcast_ref()) {
            self.identity.remove(&self.actions);
            self.base.append(&self.actions);
        }
        self.stats
            .set_orientation(if width < 315 { Vertical } else { Horizontal });
        self.speed.set_xalign(if width < 315 { 0. } else { 1. });
        self.time.set_xalign(if width < 315 { 0. } else { 1. });
    }
    fn new(a: &Ui, h: &Job) -> Self {
        let base = panel(false, 15);
        base.add_css_class("row");
        let badge = StatusIcon::new();
        let identity = panel(false, 12);
        flex(&identity);
        base.append(&identity);
        let stats = panel(false, 15);
        base.append(&stats);
        let actions = panel(false, 6);
        base.append(&actions);
        identity.append(&badge.widget);
        let texts = panel(true, 4);
        flex(&texts);
        let name = label(&h.name().unwrap_or_default(), "heading");
        clip(&name);
        name.set_tooltip_text(Some(&name.text()));
        let sub = label("", "dim");
        clip(&sub);
        texts.append(&name);
        texts.append(&sub);
        identity.append(&texts);
        let progress = panel(true, 8);
        progress.set_width_request(290);
        progress.set_hexpand(false);
        progress.set_valign(gtk::Align::Center);
        let top = panel(false, 5);
        let status = label("", "dim");
        flex(&status);
        let percent = label("", "");
        top.append(&status);
        top.append(&percent);
        progress.append(&top);
        let bar = Meter::new();
        progress.append(&bar.widget);
        stats.append(&progress);
        let right = panel(true, 4);
        right.set_width_request(114);
        let speed = label("", "");
        let time = label("", "dim");
        speed.set_xalign(1.);
        time.set_xalign(1.);
        right.append(&speed);
        right.append(&time);
        stats.append(&right);
        let click = gtk::GestureClick::new();
        let app = a.clone();
        let job = h.clone();
        click.connect_released(move |_, n, _, _| {
            app.selected.set(Some(job.id()));
            app.refresh(false);
            if n == 2 {
                app.details(job.clone())
            }
        });
        base.add_controller(click);
        let app = a.clone();
        let job = h.clone();
        let toggle = icon(
            "media-playback-pause-symbolic",
            "Pause or resume",
            move || app.toggle(job.clone()),
        );
        actions.append(&toggle);
        let menu = transfer_menu(a, h);
        let right_click = gtk::GestureClick::new();
        right_click.set_button(3);
        let target = menu.clone();
        right_click.connect_released(move |_, _, _, _| target.popup());
        base.add_controller(right_click);
        actions.append(&menu);
        base.connect_map(fade);
        let row = Self {
            identity,
            stats,
            progress,
            actions,
            base,
            name,
            sub,
            bar,
            percent,
            status,
            speed,
            time,
            toggle,
            badge,
        };
        row.adapt(a.win.width());
        row
    }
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
            let s = a.session.clone();
            let dest = a.cfg.borrow().folder.clone();
            let app = a.clone();
            work(
                &a.win,
                async move {
                    let r = inspect(s.clone(), path.display().to_string()).await?;
                    if jobs(&s).iter().any(|h| h.info_hash() == r.info_hash) {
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
        if self.cfg.borrow().queue.contains(&key) {
            self.change(|c| c.queue.retain(|k| k != &key));
            self.notify("Removed from queue");
            self.refresh(false);
            return;
        }
        let s = self.session.clone();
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
    fn refresh(self: &Ui, tick: bool) {
        let cfg = self.cfg.borrow();
        let mut all = jobs(&self.session)
            .into_iter()
            .map(|h| {
                let st = h.stats();
                (h, st)
            })
            .collect::<Vec<_>>();
        all.sort_by_key(|(h, _)| h.id());
        match self.sort.selected() {
            1 => all.sort_by_cached_key(|(h, _)| h.name().unwrap_or_default().to_lowercase()),
            2 => all.sort_by_key(|(_, st)| std::cmp::Reverse(st.total_bytes)),
            3 => all.sort_by_key(|(_, st)| {
                std::cmp::Reverse(st.live.as_ref().map_or(0, |l| l.download_speed.as_bytes()))
            }),
            _ => all.reverse(),
        }
        let mut rows = self.rows.borrow_mut();
        rows.retain(|id, r| {
            if self.session.get((*id).into()).is_none() {
                self.list.remove(&r.base);
                false
            } else {
                true
            }
        });
        let query = self.query.text().to_lowercase();
        let (mut active, mut seed, mut peers, mut done, mut total, mut visible) =
            (0, 0, 0, 0, 0, 0);
        let mut prev = None;
        let mut selected_visible = false;
        for (h, st) in &all {
            let key = h.info_hash().as_string();
            let tag = cfg.tags.get(&key).cloned().unwrap_or_default();
            let queued = cfg.queue.iter().position(|k| k == &key);
            let (d, u, p) = st
                .live
                .as_ref()
                .map(|l| {
                    (
                        l.download_speed.as_bytes(),
                        l.upload_speed.as_bytes(),
                        l.snapshot.peer_stats.live,
                    )
                })
                .unwrap_or_default();
            peers += p;
            done += st.progress_bytes;
            total += st.total_bytes;
            let paused = h.is_paused();
            let received = st.live.as_ref().map_or(0, |l| l.snapshot.fetched_bytes);
            let connecting = st
                .live
                .as_ref()
                .map_or(0, |l| l.snapshot.peer_stats.connecting);
            let state = match st.state {
                State::Error => "Error",
                State::Initializing { .. } => "Checking",
                State::Paused if queued.is_some() => "Queued",
                State::Paused => "Paused",
                State::Live if st.finished => {
                    seed += 1;
                    "Seeding"
                }
                State::Live => {
                    active += 1;
                    if d > 0 {
                        "Downloading"
                    } else if p > 0 {
                        "Waiting for data"
                    } else if connecting > 0 {
                        "Connecting"
                    } else {
                        "Finding peers"
                    }
                }
            };
            if tick
                && matches!(st.state, State::Live | State::Paused)
                && self.finished.borrow_mut().insert(key.clone(), st.finished) == Some(false)
                && st.finished
            {
                let n = gio::Notification::new("Download complete");
                n.set_body(h.name().as_deref());
                self.win.application().unwrap().send_notification(None, &n);
            }
            let row = rows.entry(h.id()).or_insert_with(|| {
                let r = Row::new(self, h);
                self.list.append(&r.base);
                r
            });
            let show = match self.filter.get() {
                1 => st.live.is_some(),
                2 => paused,
                3 => st.finished,
                4 => queued.is_some(),
                _ => true,
            } && (query.is_empty()
                || format!("{} {} {}", row.name.text(), tag, key)
                    .to_lowercase()
                    .contains(&query));
            row.base.set_visible(show);
            if !show {
                continue;
            }
            visible += 1;
            if row.base.prev_sibling() != prev {
                self.list.reorder_child_after(&row.base, prev.as_ref())
            }
            prev = Some(row.base.clone().upcast::<gtk::Widget>());
            if self.selected.get() == Some(h.id()) {
                selected_visible = true;
                row.base.add_css_class("selected")
            } else {
                row.base.remove_css_class("selected")
            }
            let ratio = (st.progress_bytes as f64 / st.total_bytes.max(1) as f64).min(1.);
            row.bar.update(ratio);
            if st.finished && !paused {
                row.bar.widget.add_css_class("seed");
            } else {
                row.bar.widget.remove_css_class("seed");
            }
            if ratio > 0. && ratio < 0.001 {
                row.percent.set_label("<0.1%");
            } else {
                row.percent.set_label(&format!("{:.1}%", ratio * 100.));
            }
            row.status.set_tooltip_text(st.error.as_deref());
            row.status.set_label(
                &queued
                    .map(|i| format!("Queued #{}", i + 1))
                    .unwrap_or_else(|| state.into()),
            );
            row.sub.set_label(&st.error.clone().unwrap_or_else(|| {
                if st.progress_bytes == 0 && received > 0 && !st.finished {
                    return format!(
                        "{} received  ·  Waiting for first verified piece",
                        size(received)
                    );
                }
                if self.win.width() < 520 || (760..930).contains(&self.win.width()) {
                    return format!("{} of {}", size(st.progress_bytes), size(st.total_bytes));
                }
                format!(
                    "{} of {}    ·    {p} {}    {}",
                    size(st.progress_bytes),
                    size(st.total_bytes),
                    if p == 1 { "peer" } else { "peers" },
                    tag
                )
            }));
            row.sub.set_tooltip_text(Some(&row.sub.text()));
            row.speed.set_label(&if paused {
                "—".into()
            } else if st.finished {
                format!("↑ {}/s", size(u))
            } else {
                format!("↓ {}/s", size(d))
            });
            row.time.set_label(&if paused {
                "".into()
            } else if st.finished {
                format!(
                    "Ratio  {:.2}",
                    st.uploaded_bytes as f64 / st.total_bytes.max(1) as f64
                )
            } else if d > 0 {
                format!(
                    "{} left",
                    eta(st.total_bytes.saturating_sub(st.progress_bytes), d)
                )
            } else {
                "—".into()
            });
            row.toggle.set_icon_name(if queued.is_some() {
                "media-playback-stop-symbolic"
            } else if paused {
                "media-playback-start-symbolic"
            } else {
                "media-playback-pause-symbolic"
            });
            row.toggle.set_tooltip_text(Some(if queued.is_some() {
                "Remove from queue and stay paused"
            } else if paused {
                "Resume"
            } else {
                "Pause"
            }));
            row.badge.update(state);
            if paused {
                row.bar.widget.add_css_class("idle")
            } else {
                row.bar.widget.remove_css_class("idle")
            }
        }
        if !selected_visible {
            self.selected.set(None)
        }
        self.list.set_visible(visible > 0);
        self.empty
            .set_visible(visible == 0 && self.pending.borrow().is_empty());
        self.metrics[2].set_label(&format!("{active} active"));
        self.metrics[3].set_label(&size(done));
        let downloading = all
            .iter()
            .filter(|(_, s)| {
                !s.finished
                    && s.live
                        .as_ref()
                        .is_some_and(|l| l.download_speed.as_bytes() > 0)
            })
            .count();
        self.notes[0].set_label(&format!("{downloading} downloading"));
        self.notes[1].set_label(&format!("{seed} seeding"));
        let pending = self.pending.borrow().len();
        self.notes[2].set_label(&if pending == 0 {
            format!("{} queued  ·  {} total", cfg.queue.len(), all.len())
        } else {
            format!("{} queued  ·  {pending} pending", cfg.queue.len())
        });
        self.notes[3].set_label(&format!("of {} selected", size(total)));
        self.gauges[0].update(active as f64 / all.len().max(1) as f64);
        self.gauges[1].update(done as f64 / total.max(1) as f64);
        let peer_label = if peers == 1 { "peer" } else { "peers" };
        let count = all.len() + pending;
        let visible = visible + pending;
        let port = self.session.listen_addr().map_or(0, |a| a.port());
        let dht = responsive_nodes(&self.session)
            .map_or_else(|| "off".into(), |(good, total)| format!("{good}/{total}"));
        let summary = if self.win.width() < 530 {
            format!(
                "●  {peers} {peer_label}   ·   Port {port}   ·   DHT {dht}   ·   {visible}/{count}"
            )
        } else {
            format!(
                "●    {peers} connected {peer_label}       ·       Port {port}       ·       DHT {dht}       ·       {visible} of {count} {}",
                if count == 1 { "transfer" } else { "transfers" }
            )
        };
        self.footer.set_label(&summary);
        if tick
            && !self.busy.get()
            && (cfg.slots == 0
                || active
                    + all
                        .iter()
                        .filter(|(_, st)| matches!(st.state, State::Initializing { paused: false }))
                        .count()
                    < cfg.slots)
            && let Some(key) = cfg.queue.first().cloned()
        {
            let next = all
                .iter()
                .find(|(h, _)| h.info_hash().as_string() == key)
                .map(|(h, _)| h.clone());
            drop(cfg);
            if let Some(h) = next
                && h.is_paused()
            {
                self.busy.set(true);
                let s = self.session.clone();
                let a = self.clone();
                let task = tokio::spawn(async move { s.unpause(&h).await });
                glib::spawn_future_local(async move {
                    let result = task.await;
                    a.busy.set(false);
                    a.change(|c| c.queue.retain(|k| k != &key));
                    if let Err(e) = result.map_err(anyhow::Error::from).and_then(|r| r) {
                        error(&a.win, e)
                    }
                });
            } else {
                self.change(|c| c.queue.retain(|k| k != &key));
                self.notify("Removed from queue");
            }
        }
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
    let art = gtk::Image::from_paintable(logo.paintable().as_ref());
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
        session: s,
        lan_enabled: cfg.lan,
        lookups,
        pending: Default::default(),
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
        finished: Default::default(),
    });
    let first = gtk::ToggleButton::with_label("All");
    let mut tab_buttons = vec![];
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
        tab_buttons.push(b);
    }
    first.set_active(true);
    picker.connect_selected_notify(move |p| tab_buttons[p.selected() as usize].set_active(true));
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
            let s = app.session.clone();
            work(
                &app.win,
                async move {
                    for h in jobs(&s) {
                        if pause && !h.is_paused() {
                            s.pause(&h).await?
                        } else if !pause && h.is_paused() {
                            s.unpause(&h).await?
                        }
                    }
                    Ok(())
                },
                |_| (),
            )
        });
        b.add_css_class("flat");
        bulk.append(&b);
    }
    let app = a.clone();
    let resize = gtk::DrawingArea::new();
    resize.set_can_target(false);
    shell.add_overlay(&resize);
    resize.connect_resize(move |_, width, height| {
        let narrow = width < 610;
        let condensed = width < 480;
        shortcuts.set_visible(!condensed);
        menu.set_visible(condensed);
        brand.set_visible(width > 235);
        logo.set_visible(width > 200);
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
        art.set_visible(height >= 460);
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
        for row in app.rows.borrow().values() {
            row.adapt(width)
        }
        let app = app.clone();
        glib::idle_add_local_once(move || app.refresh(false));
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
    let app = a.clone();
    glib::timeout_add_seconds_local(1, move || {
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
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()?;
    let _enter = rt.enter();
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if let Some(cmd) = args.first() {
        match cmd.as_str() {
            "--version" => {
                println!("Flow {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--help" => {
                println!(
                    "flow [FILE.torrent | MAGNET | URL]…\nflow create SOURCE OUTPUT.torrent [TRACKER…]"
                );
                return Ok(());
            }
            "create" => {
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
            _ => {}
        }
    }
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
                let src = if t.starts_with("magnet:")
                    || t.starts_with("http://")
                    || t.starts_with("https://")
                    || (t.len() == 40 && t.bytes().all(|b| b.is_ascii_hexdigit()))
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
