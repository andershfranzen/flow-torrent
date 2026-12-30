use super::*;
use librqbit::{
    ManagedTorrentState, TorrentStats, TorrentStatsState as State, api::TorrentIdOrHash,
};
use std::cmp::Reverse;

pub(super) struct Row {
    job: Job,
    key: String,
    name_lower: String,
    tag: String,
    search: String,
    rendered: Option<RowState>,
    finished: Option<bool>,
    visible: bool,
    identity: Panel,
    stats: Panel,
    progress: Panel,
    pub(super) actions: Panel,
    pub(super) base: Panel,
    sub: Label,
    bar: Meter,
    percent: Label,
    status: Label,
    rates: Panel,
    speed: Label,
    time: Label,
    pub(super) toggle: Button,
    toggle_label: IconLabel,
    badge: StatusIcon,
}
impl Row {
    pub(super) fn adapt(&self, width: i32) {
        let compact = width < 760;
        self.base
            .set_orientation(if compact { Vertical } else { Horizontal });
        self.base.set_spacing(if compact { 8 } else { 15 });
        self.progress.set_width_request(if compact {
            -1
        } else {
            (width * 26 / 100).clamp(166, 500)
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
        let inline = width < 315;
        self.rates
            .set_orientation(if inline { Horizontal } else { Vertical });
        self.speed.set_hexpand(inline);
        self.speed.set_xalign(if inline { 0. } else { 1. });
    }
    fn new(a: &Ui, h: &Job) -> Self {
        let base = panel(false, 15);
        base.add_css_class("row");
        base.set_accessible_role(gtk::AccessibleRole::ListItem);
        base.set_focusable(true);
        let app = Rc::downgrade(a);
        let id = h.id();
        base.connect_has_focus_notify(move |row| {
            if row.has_focus()
                && let Some(app) = app.upgrade()
            {
                app.select(id);
            }
        });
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
        let title = h.name().unwrap_or_default();
        let name = label(&title, "heading");
        clip(&name);
        name.set_tooltip_text(Some(&title));
        let sub = label("", "dim");
        clip(&sub);
        // Setting tooltip text on a mapped widget makes GTK pick the widget
        // under the pointer again. Read the full subtitle on demand instead.
        sub.set_has_tooltip(true);
        sub.connect_query_tooltip(|label, _, _, _, tooltip| {
            tooltip.set_text(Some(&label.text()));
            true
        });
        texts.append(&name);
        texts.append(&sub);
        identity.append(&texts);
        let progress = panel(true, 8);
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
        time.set_xalign(1.);
        right.append(&speed);
        right.append(&time);
        stats.append(&right);
        let click = gtk::GestureClick::new();
        let app = Rc::downgrade(a);
        let job = h.clone();
        click.connect_released(move |gesture, n, _, _| {
            let Some(app) = app.upgrade() else { return };
            // Enter and Space belong to the clicked row, even after filtering.
            if let Some(row) = gesture.widget() {
                row.grab_focus();
            }
            if n == 2 {
                app.details(job.clone())
            }
        });
        base.add_controller(click);
        let app = Rc::downgrade(a);
        let job = h.clone();
        let toggle = Button::from_icon_name("media-playback-pause-symbolic");
        toggle.add_css_class("flat");
        let toggle_label = IconLabel::new(&toggle);
        toggle.connect_clicked(move |_| {
            if let Some(app) = app.upgrade() {
                app.toggle(job.clone());
            }
        });
        actions.append(&toggle);
        let menu = transfer_menu(a, h);
        let app = Rc::downgrade(a);
        menu.connect_active_notify(move |menu| {
            if menu.is_active()
                && let Some(app) = app.upgrade()
            {
                app.select(id);
            }
        });
        let keys = gtk::EventControllerKey::new();
        let target = menu.clone();
        keys.connect_key_pressed(move |keys, key, _, mods| {
            let mods = mods & gtk::accelerator_get_default_mod_mask();
            if ((key == gdk::Key::Menu && mods.is_empty())
                || (key == gdk::Key::F10 && mods == gdk::ModifierType::SHIFT_MASK))
                && keys.widget().is_some_and(|row| row.has_focus())
            {
                target.popup();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        base.add_controller(keys);
        let right_click = gtk::GestureClick::new();
        right_click.set_button(gdk::BUTTON_SECONDARY);
        let app = Rc::downgrade(a);
        let job = h.clone();
        right_click.connect_released(move |gesture, _, x, y| {
            let (Some(app), Some(row)) = (app.upgrade(), gesture.widget()) else {
                return;
            };
            row.grab_focus();
            app.select(job.id());
            // Gesture coordinates are local to the row, not the overflow button.
            // Keep the button's own popover and its alignment independent.
            let pop = transfer_popover(&app, &job);
            pop.set_parent(&row);
            pop.set_halign(gtk::Align::Start);
            pop.set_pointing_to(Some(&gdk::Rectangle::new(
                x.round() as i32,
                y.round() as i32,
                1,
                1,
            )));
            pop.connect_closed(|pop| pop.unparent());
            pop.popup();
        });
        base.add_controller(right_click);
        actions.append(&menu);
        let row = Self {
            identity,
            stats,
            progress,
            actions,
            base,
            name_lower: title.to_lowercase(),
            job: h.clone(),
            key: h.info_hash().as_string(),
            tag: String::new(),
            search: String::new(),
            rendered: None,
            finished: None,
            visible: true,
            sub,
            bar,
            percent,
            status,
            rates: right,
            speed,
            time,
            toggle,
            toggle_label,
            badge,
        };
        row.adapt(a.content_width.get());
        row
    }

    fn matches(&mut self, tag: &str, query: &str) -> bool {
        if self.tag != tag {
            tag.clone_into(&mut self.tag);
            self.search.clear();
            self.rendered = None;
        }
        if query.is_empty() {
            return true;
        }
        if self.search.is_empty() {
            self.search = format!("{} {} {}", self.name_lower, tag.to_lowercase(), self.key);
        }
        self.search.contains(query)
    }

    fn render(&mut self, state: RowState) {
        if self.rendered.as_ref() == Some(&state) {
            return;
        }
        let ratio = (state.done as f64 / state.total.max(1) as f64).min(1.);
        self.bar.update(ratio);
        if state.finished && !state.paused {
            self.bar.widget.add_css_class("seed");
        } else {
            self.bar.widget.remove_css_class("seed");
        }
        if state.paused {
            self.bar.widget.add_css_class("idle");
        } else {
            self.bar.widget.remove_css_class("idle");
        }
        if ratio > 0. && ratio < 0.001 {
            self.percent.set_label("<0.1%");
        } else if ratio >= 0.9995 && state.done < state.total {
            self.percent.set_label("99.9%");
        } else {
            self.percent.set_label(&format!("{:.1}%", ratio * 100.));
        }
        self.status.set_tooltip_text(state.error.as_deref());
        if let Some(i) = state.queued {
            self.status.set_label(&format!("Queued #{}", i + 1));
        } else {
            self.status.set_label(state.status);
        }
        self.badge.update(state.status);
        let text = state.subtitle(&self.tag);
        if self.sub.label() != text {
            self.sub.set_label(&text);
            // Keep an open tooltip current even when the pointer stays still.
            if self.sub.state_flags().contains(gtk::StateFlags::PRELIGHT) {
                self.sub.trigger_tooltip_query();
            }
        }
        if state.paused || state.error.is_some() {
            self.speed.set_label("—");
            self.time.set_label("");
        } else if state.finished {
            self.speed.set_label(&format!("↑ {}/s", size(state.up)));
            self.time.set_label(&format!(
                "Ratio  {:.2}",
                state.uploaded as f64 / state.total.max(1) as f64
            ));
        } else {
            self.speed.set_label(&format!("↓ {}/s", size(state.down)));
            if state.down == 0 {
                self.time.set_label("—");
            } else {
                self.time.set_label(&format!(
                    "{} left",
                    eta(state.total.saturating_sub(state.done), state.down)
                ));
            }
        }
        let (icon, tip) = if state.queued.is_some() {
            (
                "media-playback-stop-symbolic",
                "Remove from queue and stay paused",
            )
        } else if state.error.is_some() {
            ("view-refresh-symbolic", "Retry")
        } else if state.paused {
            ("media-playback-start-symbolic", "Resume")
        } else {
            ("media-playback-pause-symbolic", "Pause")
        };
        self.toggle.set_icon_name(icon);
        self.toggle_label.update(&self.toggle, tip);
        self.rendered = Some(state);
    }
}

pub(super) fn brief(width: i32) -> bool {
    width < 520 || (760..870).contains(&width)
}

// Keep raw display values so unchanged transfers skip formatting and GTK updates.
#[derive(PartialEq)]
struct RowState {
    status: &'static str,
    error: Option<String>,
    queued: Option<usize>,
    paused: bool,
    finished: bool,
    brief: bool,
    peers: u32,
    done: u64,
    total: u64,
    received: u64,
    uploaded: u64,
    down: u64,
    up: u64,
}

impl RowState {
    fn subtitle(&self, tag: &str) -> String {
        if let Some(error) = &self.error {
            return error.clone();
        }
        if self.received > 0 {
            return format!(
                "{} received  ·  Waiting for first verified piece",
                size(self.received)
            );
        }
        let progress = format!("{} of {}", size(self.done), size(self.total));
        if self.brief {
            return progress;
        }
        let peers = self.peers;
        let unit = if peers == 1 { "peer" } else { "peers" };
        if tag.is_empty() {
            format!("{progress}    ·    {peers} {unit}")
        } else {
            format!("{progress}    ·    {peers} {unit}  ·  {tag}")
        }
    }
}

// Pending lookups share the footer with the last rendered transfer list.
#[derive(Clone, Copy, Default)]
pub(super) struct TransferCounts {
    count: usize,
    visible: usize,
    peers: u32,
}

#[derive(Default)]
struct Totals {
    active: usize,
    checking: usize,
    seed: usize,
    downloading: usize,
    peers: u32,
    done: u64,
    total: u64,
}

impl Totals {
    // All jobs contribute to the dashboard, including rows hidden by a filter.
    fn record(
        &mut self,
        h: &Job,
        st: TorrentStats,
        queued: Option<usize>,
        brief: bool,
    ) -> RowState {
        let (down, up, connected, connecting, received) = st
            .live
            .as_ref()
            .map(|l| {
                (
                    l.download_speed.as_bytes(),
                    l.upload_speed.as_bytes(),
                    l.snapshot.peer_stats.live,
                    l.snapshot.peer_stats.connecting,
                    l.snapshot.fetched_bytes,
                )
            })
            .unwrap_or_default();

        let paused = match st.state {
            State::Paused => true,
            State::Initializing { paused } => paused,
            State::Live => false,
            State::Error => h.is_paused(),
        };
        let status = match st.state {
            State::Error => "Error",
            State::Initializing { paused } => {
                self.checking += usize::from(!paused);
                "Checking"
            }
            State::Paused if queued.is_some() => "Queued",
            State::Paused => "Paused",
            State::Live if st.finished => {
                self.seed += 1;
                "Seeding"
            }
            State::Live => {
                self.active += 1;
                if down > 0 {
                    self.downloading += 1;
                    "Downloading"
                } else if connected > 0 {
                    "Waiting for data"
                } else if connecting > 0 {
                    "Connecting"
                } else {
                    "Finding peers"
                }
            }
        };

        self.peers += connected;
        self.done += st.progress_bytes;
        self.total += st.total_bytes;
        RowState {
            status,
            error: st.error,
            queued,
            paused,
            finished: st.finished,
            brief,
            peers: connected,
            done: st.progress_bytes,
            total: st.total_bytes,
            received: if st.progress_bytes == 0 && !st.finished {
                received
            } else {
                0
            },
            uploaded: if st.finished { st.uploaded_bytes } else { 0 },
            down,
            up: if st.finished { up } else { 0 },
        }
    }
}

impl App {
    pub(super) fn select(&self, id: usize) {
        let old = self.selected.replace(Some(id));
        if old == Some(id) {
            return;
        }
        let rows = self.rows.borrow();
        if let Some(row) = old.and_then(|id| rows.get(&id)) {
            row.base.remove_css_class("selected");
        }
        if let Some(row) = rows.get(&id) {
            row.base.add_css_class("selected");
        }
    }

    pub(super) fn refresh(self: &Ui, tick: bool) {
        if self.win.application().is_none() {
            return;
        }
        let cfg = self.cfg.borrow();
        let queue: HashMap<_, _> = cfg
            .queue
            .iter()
            .enumerate()
            .map(|(i, key)| (key.as_str(), i))
            .collect();
        let query = self.query.text().to_lowercase();
        let brief = brief(self.content_width.get());
        let all = jobs(&self.session);
        let count = all.len();
        let mut rows = self.rows.borrow_mut();
        if rows.len() != count {
            self.list_transition.begin();
        }
        let mut order = Vec::with_capacity(count);
        let mut totals = Totals::default();
        let mut counts = [0usize; FILTERS.len()];
        let filter = self.filter.selected() as usize;
        for h in &all {
            let create_row = || {
                let r = Row::new(self, h);
                self.list.append(&r.base);
                r
            };
            let row = rows.entry(h.id()).or_insert_with(create_row);
            // The persistent session may reuse a removed transfer's numeric ID.
            if !Arc::ptr_eq(&row.job, h) {
                self.list.remove(&row.base);
                if self.selected.get() == Some(h.id()) {
                    self.selected.set(None);
                }
                *row = create_row();
            }
            let queued = queue.get(row.key.as_str()).copied();
            let st = summary_stats(h);
            let live = st.live.is_some();
            if tick
                && matches!(st.state, State::Live | State::Paused)
                && row.finished.replace(st.finished) == Some(false)
                && st.finished
            {
                let n = gio::Notification::new("Download complete");
                n.set_body(h.name().as_deref());
                self.win.application().unwrap().send_notification(None, &n);
            }
            let state = totals.record(h, st, queued, brief);
            let tag = cfg.tags.get(&row.key).map_or("", String::as_str);
            let matches = [true, live, state.paused, state.finished, queued.is_some()];
            for (counter, matched) in counts.iter_mut().zip(matches) {
                *counter += usize::from(matched);
            }
            let show = matches[filter] && row.matches(tag, &query);
            if show != row.visible {
                row.visible = show;
                row.base.set_visible(show);
            }
            if !show {
                if self.selected.get() == Some(h.id()) {
                    row.base.remove_css_class("selected");
                    self.selected.set(None);
                }
                continue;
            }
            order.push((h.id(), state.total, state.down));
            row.render(state);
        }
        if rows.len() > count {
            let ids: std::collections::HashSet<_> = all.iter().map(|h| h.id()).collect();
            rows.retain(|id, row| {
                if ids.contains(id) {
                    return true;
                }
                self.list.remove(&row.base);
                if self.selected.get() == Some(*id) {
                    self.selected.set(None);
                }
                false
            });
        }
        let visible = order.len();
        self.reorder(&rows, order);
        drop(rows);
        if tick {
            self.nodes.set(responsive_nodes(&self.session));
        }
        for (label, count) in self.filter_counts.iter().zip(counts) {
            label.set_label(&count.to_string());
        }
        self.update_summary(&totals, count, visible, cfg.queue.len());
        if !cfg.queue.is_empty()
            && (cfg.slots == 0 || totals.active + totals.checking < cfg.slots)
            && !self.busy.replace(true)
        {
            let app = self.clone();
            glib::spawn_future_local(async move {
                app.fill_slots().await;
                app.refresh(false);
                app.busy.set(false);
            });
        }
    }

    fn reorder(&self, rows: &HashMap<usize, Row>, mut order: Vec<(usize, u64, u64)>) {
        match self.sort.selected() {
            1 => order.sort_unstable_by_key(|&(id, _, _)| (&rows[&id].name_lower, id)),
            2 => order.sort_unstable_by_key(|&(id, size, _)| (Reverse(size), id)),
            3 => order.sort_unstable_by_key(|&(id, _, speed)| (Reverse(speed), id)),
            _ => order.sort_unstable_by_key(|&(id, _, _)| Reverse(id)),
        }
        let mut prev = None;
        for (id, _, _) in order {
            let base = &rows[&id].base;
            if base.prev_sibling().as_ref() != prev {
                self.list.reorder_child_after(base, prev);
            }
            prev = Some(base.upcast_ref::<gtk::Widget>());
        }
    }

    fn update_summary(&self, totals: &Totals, count: usize, visible: usize, queued: usize) {
        let Totals {
            active,
            downloading,
            seed,
            peers,
            done,
            total,
            ..
        } = *totals;
        self.list.set_visible(visible > 0);
        self.metrics[2].set_label(&format!("{active} running"));
        self.metrics[3].set_label(&size(done));
        self.notes[0].set_label(&format!("{downloading} downloading"));
        self.notes[1].set_label(&format!("{seed} seeding"));
        self.notes[3].set_label(&format!("of {} selected", size(total)));
        self.gauges[0].update(active as f64 / count.max(1) as f64);
        self.gauges[1].update(done as f64 / total.max(1) as f64);
        self.transfer_counts.set(TransferCounts {
            count,
            visible,
            peers,
        });
        self.update_lookup_summary(queued);
    }

    pub(super) fn update_lookup_summary(&self, queued: usize) {
        let TransferCounts {
            count,
            visible,
            peers,
        } = self.transfer_counts.get();
        let pending = self.pending.borrow().len();
        self.empty.update(visible == 0 && pending == 0, count > 0);
        self.bulk.set_sensitive(count > 0);
        self.notes[2].set_label(&if pending == 0 {
            format!("{queued} queued  ·  {count} total")
        } else {
            format!("{queued} queued  ·  {pending} pending")
        });
        let peer_label = if peers == 1 { "peer" } else { "peers" };
        let count = count + pending;
        let visible = visible + pending;
        let port = self.session.listen_addr().map_or(0, |a| a.port());
        let dht = self
            .nodes
            .get()
            .map_or_else(|| "off".into(), |(good, total)| format!("{good}/{total}"));
        let summary = if self.content_width.get() < 530 {
            format!(
                "●  {peers} {peer_label}   ·   Port {port}   ·   DHT {dht}   ·   {visible}/{count}"
            )
        } else {
            format!(
                "●    {peers} connected {peer_label}    ·    Port {port}    ·    DHT {dht}    ·    {visible} of {count} {}",
                if count == 1 { "transfer" } else { "transfers" }
            )
        };
        self.footer.set_label(&summary);
    }

    fn queue_head(&self) -> Option<Job> {
        let cfg = self.cfg.borrow();
        if cfg.queue.is_empty() || !cfg.has_slot(&self.session) {
            return None;
        }
        // Discard a run of stale keys with a single settings write.
        let next = cfg.queue.iter().enumerate().find_map(|(i, key)| {
            let job = self.session.get(TorrentIdOrHash::parse(key).ok()?)?;
            (job.is_paused() && job.info_hash().as_string() == *key).then_some((i, job))
        });
        let stale = next.as_ref().map_or(cfg.queue.len(), |(i, _)| *i);
        drop(cfg);
        if stale != 0
            && !self.change(|c| {
                c.queue.drain(..stale);
            })
        {
            return None;
        }
        next.map(|(_, job)| job)
    }

    async fn fill_slots(self: &Ui) {
        while let Some(app) = self.win.application()
            && let Some(h) = self.queue_head()
        {
            // Starting during the initial check can leave the job paused when
            // the check finishes. Keep its place and recheck after yielding.
            if h.with_state(|s| matches!(s, ManagedTorrentState::Initializing(_))) {
                glib::timeout_future(Duration::from_millis(50)).await;
                continue;
            }

            // Closing the last window must let this start and any requested
            // pause reach disk before Session::stop. Never start the next job
            // once the window has detached from the application.
            let _hold = app.hold();
            self.starting.replace(Some(QueueStart {
                job: h.clone(),
                pause_requested: None,
            }));
            let s = self.session.for_task();
            let job = h.clone();
            let task = tokio::spawn(async move { s.unpause(&job).await });
            // Give GTK a turn even when the worker finishes immediately.
            glib::timeout_future(Duration::from_millis(1)).await;
            let result = task.await.map_err(anyhow::Error::from).and_then(|r| r);
            let requested = self.starting.take().and_then(|start| start.pause_requested);
            if !self
                .session
                .get(h.id().into())
                .is_some_and(|j| Arc::ptr_eq(&j, &h))
            {
                continue;
            }
            if let Err(e) = result {
                error(&self.win, e);
            }
            if let Some(pause) = requested {
                if pause
                    && !h.is_paused()
                    && let Err(e) = self.session.pause(&h).await
                {
                    error(&self.win, e);
                }
                // The user removed this entry. Leave any later edits alone.
                continue;
            }
            let key = h.info_hash().as_string();
            if self.cfg.borrow().queue.contains(&key)
                && !self.change(|c| c.queue.retain(|k| k != &key))
            {
                break;
            }
        }
    }
}
