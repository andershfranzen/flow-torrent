use super::*;
use gtk::{
    DrawingArea,
    cairo::{LineCap, LineJoin, LinearGradient},
};
use std::time::Instant;

fn motion(w: &impl IsA<gtk::Widget>) -> bool {
    w.is_mapped() && w.settings().is_gtk_enable_animations()
}
// Use the frame clock only while the value is changing.
fn ease<W: IsA<gtk::Widget>>(w: &W, ms: i64, f: impl Fn(&W, f64) + 'static) {
    if !motion(w) {
        f(w, 1.);
        return;
    }
    f(w, 0.);
    let begin = std::cell::OnceCell::new();
    w.add_tick_callback(move |widget, clock| {
        if !motion(widget) {
            f(widget, 1.);
            return glib::ControlFlow::Break;
        }
        let now = clock.frame_time();
        let start = *begin.get_or_init(|| now);
        let t = ((now - start) as f64 / (ms * 1000) as f64).clamp(0., 1.);
        f(widget, 1. - (1. - t).powi(3));
        if t >= 1. {
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
}

pub fn slide(child: &impl IsA<gtk::Widget>) -> gtk::Revealer {
    gtk::Revealer::builder()
        .child(child)
        .transition_type(gtk::RevealerTransitionType::SlideRight)
        .transition_duration(0)
        .build()
}

// Keep just the last painted viewport above the live, interactive list. This
// also covers empty results without animating every row on a filter change.
pub struct ListTransition {
    viewport: gtk::ScrolledWindow,
    previous: gtk::Picture,
}

impl ListTransition {
    pub fn new(overlay: &gtk::Overlay, viewport: &gtk::ScrolledWindow) -> Self {
        let previous = gtk::Picture::builder()
            .can_target(false)
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build();
        overlay.add_overlay(&previous);
        Self {
            viewport: viewport.clone(),
            previous,
        }
    }

    pub fn finish(&self) {
        self.previous.set_paintable(gdk::Paintable::NONE);
    }

    pub fn begin(&self) {
        if !motion(&self.viewport) {
            self.finish();
            return;
        }
        let image = gtk::WidgetPaintable::new(Some(&self.viewport)).current_image();
        self.previous.set_paintable(Some(&image));
        ease(&self.previous, 150, move |layer, t| {
            if layer.paintable().as_ref() != Some(&image) {
                return;
            }
            layer.set_opacity(1. - t);
            if t >= 1. {
                layer.set_paintable(gdk::Paintable::NONE);
            }
        });
    }
}

pub struct EmptyState {
    pub widget: Panel,
    pub action: Button,
    icon: gtk::Image,
    title: Label,
    hint: Label,
}

impl EmptyState {
    pub fn new() -> Self {
        let widget = gtk::Box::builder()
            .orientation(Vertical)
            .spacing(8)
            .css_classes(["empty-state"])
            .vexpand(true)
            .valign(gtk::Align::Center)
            .halign(gtk::Align::Center)
            .build();
        let icon = gtk::Image::builder()
            .pixel_size(40)
            .halign(gtk::Align::Center)
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build();
        let title = gtk::Label::builder()
            .accessible_role(gtk::AccessibleRole::Heading)
            .css_classes(["title"])
            .wrap(true)
            .justify(gtk::Justification::Center)
            .build();
        let hint = gtk::Label::builder()
            .css_classes(["hint"])
            .wrap(true)
            .justify(gtk::Justification::Center)
            .build();
        let action = Button::new();
        action.set_halign(gtk::Align::Center);
        widget.append(&icon);
        widget.append(&title);
        widget.append(&hint);
        widget.append(&action);
        Self {
            widget,
            action,
            icon,
            title,
            hint,
        }
    }

    pub fn adapt(&self, viewport_height: i32) {
        self.icon.set_visible(viewport_height >= 255);
        self.hint.set_visible(viewport_height >= 165);
    }

    pub fn update(&self, visible: bool, filtered: bool) {
        self.widget.set_visible(visible);
        if !visible {
            return;
        }
        let (icon, title, hint, action) = if filtered {
            (
                "system-search-symbolic",
                "No matching transfers",
                "Try a different search or show all transfers.",
                "Clear filters",
            )
        } else {
            (
                "folder-download-symbolic",
                "No transfers yet",
                "Drop a torrent file here or paste a magnet link with Ctrl+V.",
                "Open torrent file",
            )
        };
        if self.title.label() != title {
            self.icon.set_icon_name(Some(icon));
            self.title.set_label(title);
            self.hint.set_label(hint);
            self.action.set_label(action);
        }
    }
}

pub struct Meter {
    pub widget: gtk::ProgressBar,
    target: Rc<Cell<f64>>,
}
impl Meter {
    pub fn new() -> Self {
        Self {
            widget: gtk::ProgressBar::new(),
            target: Rc::new(Cell::new(-1.)),
        }
    }
    pub fn update(&self, end: f64) {
        let end = end.clamp(0., 1.);
        let prev = self.target.replace(end);
        if prev == end {
            return;
        }
        let start = self.widget.fraction();
        if prev < 0. || start == end {
            self.widget.set_fraction(end);
            return;
        }
        let latest = self.target.clone();
        ease(&self.widget, 240, move |bar, t| {
            if latest.get() == end {
                bar.set_fraction(start + (end - start) * t)
            }
        });
    }
}

pub const RATE_INTERVAL: Duration = Duration::from_millis(125);
const RATE_WINDOW: Duration = Duration::from_millis(750);
const HISTORY: Duration = Duration::from_secs(48);

fn pixels_per_second(width: i32) -> f64 {
    (width - 8).max(1) as f64 / HISTORY.as_secs_f64()
}

#[derive(Default)]
pub struct Rates(VecDeque<(Instant, [u64; 2])>);

impl Rates {
    // Use elapsed time rather than assuming GLib dispatched the timer on time.
    pub fn sample(&mut self, now: Instant, bytes: [u64; 2]) -> [u64; 2] {
        while self.0.len() > 1 && now.duration_since(self.0[1].0) >= RATE_WINDOW {
            self.0.pop_front();
        }
        let rates = match self.0.front() {
            Some(&(start, old)) if now > start && now - start < Duration::from_secs(2) => {
                let seconds = (now - start).as_secs_f64();
                std::array::from_fn(|i| {
                    (bytes[i].saturating_sub(old[i]) as f64 / seconds).round() as u64
                })
            }
            _ => [0; 2],
        };
        self.0.push_back((now, bytes));
        rates
    }
}

#[derive(Default)]
struct HistorySamples {
    values: VecDeque<(Instant, u64)>,
    peak: u64,
    idle_since: Option<Instant>,
}

impl HistorySamples {
    // Update the scale at sample time, once for all animation frames.
    fn push(&mut self, now: Instant, value: u64, width: i32) -> bool {
        let old_peak = self.peak;
        let mut expired_peak = false;
        while let Some(&(at, old)) = self.values.front() {
            if now - at <= HISTORY + RATE_INTERVAL {
                break;
            }
            expired_peak |= old == self.peak;
            self.values.pop_front();
        }
        if expired_peak && value < self.peak {
            self.peak = self.values.iter().map(|&(_, v)| v).max().unwrap_or(0);
        }
        self.peak = self.peak.max(value);
        if self.peak == 0 {
            // Keep a baseline for the next burst without animating a flat graph.
            self.values.clear();
        }
        let redraw = if value != 0 || self.peak == 0 {
            self.idle_since = None;
            value != 0
        } else {
            // Interpolate down to the first zero. After that only the history
            // scrolls. Compare both times at the current width after a resize.
            let since = *self.idle_since.get_or_insert(now);
            let scale = pixels_per_second(width);
            let pixel = |at: Instant| (at.duration_since(since).as_secs_f64() * scale).floor();
            since == now
                || self
                    .values
                    .back()
                    .is_some_and(|&(at, _)| pixel(at) != pixel(now))
        };
        self.values.push_back((now, value));
        redraw || old_peak != self.peak
    }

    fn animating(&self, now: Instant) -> bool {
        self.peak > 0
            && self.values.back().is_some_and(|&(at, _)| {
                now.duration_since(self.idle_since.unwrap_or(at)) < RATE_INTERVAL
            })
    }
}

pub struct History {
    pub widget: DrawingArea,
    samples: Rc<RefCell<HistorySamples>>,
    animating: Rc<Cell<bool>>,
}
impl History {
    pub fn new(download: bool) -> Self {
        let widget = DrawingArea::new();
        widget.add_css_class(if download { "download" } else { "seed" });
        flex(&widget);
        let samples = Rc::new(RefCell::new(HistorySamples::default()));
        let values = samples.clone();
        widget.set_tooltip_text(Some("Transfer speed over the last 48 seconds"));
        widget.set_draw_func(move |widget, c, w, h| {
            let s = values.borrow();
            let peak = s.peak;
            let width = w as f64;
            let height = h as f64;
            let baseline = height - 4.;
            let color = widget.color();
            let (r, g, b) = (
                color.red() as f64,
                color.green() as f64,
                color.blue() as f64,
            );
            if h >= 50 {
                c.set_line_width(1.);
                c.set_source_rgba(r, g, b, 0.13);
                for i in 0..=2 {
                    let y = (5. + (baseline - 5.) * i as f64 / 2.).floor() + 0.5;
                    c.move_to(0., y);
                    c.line_to(width, y);
                }
                let _ = c.stroke();
            }
            if peak == 0 {
                c.set_source_rgba(r, g, b, 0.42);
                c.set_line_width(1.5);
                c.set_dash(&[2., 4.], 0.);
                c.move_to(0., baseline);
                c.line_to(width, baseline);
                let _ = c.stroke();
                return;
            }
            // Render one sample behind so the leading dot moves continuously
            // between measured values without predicting future throughput.
            let now = Instant::now();
            let lag = if motion(widget) {
                RATE_INTERVAL.as_secs_f64()
            } else {
                0.
            };
            let right = width - 4.;
            let scale = pixels_per_second(w);
            let mut px = 0.;
            let mut py = baseline;
            c.move_to(px, py);
            let vertical_scale = (height - 9.) / peak as f64;
            for &(at, value) in &s.values {
                let x = right - (now.duration_since(at).as_secs_f64() - lag) * scale;
                let y = baseline - vertical_scale * value as f64;
                if x > right {
                    py += (y - py) * ((right - px) / (x - px)).clamp(0., 1.);
                    break;
                }
                if y == py {
                    c.line_to(x, y);
                } else {
                    let mid = (px + x) / 2.;
                    c.curve_to(mid, py, mid, y, x, y);
                }
                px = x;
                py = y;
            }
            c.line_to(right, py);
            c.set_line_width(2.);
            c.set_line_cap(LineCap::Round);
            c.set_line_join(LineJoin::Round);
            c.set_source_rgb(r, g, b);
            let _ = c.stroke_preserve();
            c.line_to(right, height);
            c.line_to(0., height);
            c.close_path();
            let fill = LinearGradient::new(0., 0., 0., height);
            fill.add_color_stop_rgba(0., r, g, b, 0.42);
            fill.add_color_stop_rgba(1., r, g, b, 0.01);
            let _ = c.set_source(&fill);
            let _ = c.fill();
            c.set_source_rgb(r, g, b);
            c.arc(right, py, 3., 0., std::f64::consts::TAU);
            let _ = c.fill();
        });
        Self {
            widget,
            samples,
            animating: Default::default(),
        }
    }
    #[cfg(test)]
    pub fn sample_count(&self) -> usize {
        self.samples.borrow().values.len()
    }
    pub fn push(&self, now: Instant, value: u64) {
        let width = self.widget.width();
        if !self.samples.borrow_mut().push(now, value, width) || self.animating.get() {
            return;
        }
        if !self.samples.borrow().animating(now) || !motion(&self.widget) {
            self.widget.queue_draw();
            return;
        }
        self.animating.set(true);
        let values = self.samples.clone();
        let active = self.animating.clone();
        self.widget.add_tick_callback(move |widget, _| {
            widget.queue_draw();
            if !values.borrow().animating(Instant::now()) || !motion(widget) {
                active.set(false);
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }
}

pub fn menu_item(
    popover: &gtk::Popover,
    icon: &str,
    text: &str,
    key: &str,
    run: impl Fn() + 'static,
) -> Button {
    menu_item_parts(popover, icon, text, key, run).0
}

fn menu_item_parts(
    popover: &gtk::Popover,
    icon: &str,
    text: &str,
    key: &str,
    run: impl Fn() + 'static,
) -> (Button, gtk::Image, Label) {
    let pop = popover.downgrade();
    let button = Button::new();
    button.connect_clicked(move |_| {
        if let Some(p) = pop.upgrade() {
            p.popdown()
        }
        run()
    });
    button.add_css_class("menuitem");
    let line = panel(false, 12);
    let image = gtk::Image::from_icon_name(icon);
    line.append(&image);
    let title = label(text, "");
    flex(&title);
    line.append(&title);
    if !key.is_empty() {
        line.append(&label(key, "dim"))
    }
    button.set_child(Some(&line));
    (button, image, title)
}

pub fn transfer_menu(a: &Ui, h: &Job) -> gtk::MenuButton {
    let menu = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .tooltip_text("Transfer actions")
        .valign(gtk::Align::Center)
        .build();
    menu.add_css_class("more");
    // Most rows never open a menu. Build its widget tree on first use.
    let app = Rc::downgrade(a);
    let job = h.clone();
    menu.set_create_popup_func(move |menu| {
        if menu.popover().is_none()
            && let Some(app) = app.upgrade()
        {
            menu.set_popover(Some(&transfer_popover(&app, &job)));
        }
    });
    menu
}

pub(super) fn transfer_popover(a: &Ui, h: &Job) -> gtk::Popover {
    let pop = gtk::Popover::new();
    pop.set_has_arrow(false);
    pop.set_halign(gtk::Align::End);
    let list = panel(true, 2);
    list.set_width_request(215);
    pop.set_child(Some(&list));
    let action = |run: fn(&Ui, Job)| {
        let app = Rc::downgrade(a);
        let job = h.clone();
        move || {
            if let Some(app) = app.upgrade() {
                run(&app, job.clone())
            }
        }
    };
    list.append(&menu_item(
        &pop,
        "dialog-information-symbolic",
        "Details & files",
        "Enter",
        action(App::details),
    ));
    let (toggle, image, title) = menu_item_parts(
        &pop,
        "media-playback-pause-symbolic",
        "Pause",
        "Space",
        action(App::toggle),
    );
    list.append(&toggle);
    let job = h.clone();
    let app = Rc::downgrade(a);
    pop.connect_show(move |_| {
        let Some(app) = app.upgrade() else { return };
        let queued = app
            .cfg
            .borrow()
            .queue
            .contains(&job.info_hash().as_string());
        let (text, icon) = if queued {
            ("Leave queue", "media-playback-stop-symbolic")
        } else if job.with_state(|s| matches!(s, librqbit::ManagedTorrentState::Error(_))) {
            ("Retry", "view-refresh-symbolic")
        } else if job.is_paused() {
            ("Resume", "media-playback-start-symbolic")
        } else {
            ("Pause", "media-playback-pause-symbolic")
        };
        image.set_icon_name(Some(icon));
        title.set_label(text);
    });
    list.append(&menu_item(
        &pop,
        "folder-open-symbolic",
        "Open folder",
        "",
        action(|app, job| {
            let uri = gio::File::for_path(job.output_folder()).uri();
            if let Err(e) = gio::AppInfo::launch_default_for_uri(&uri, gio::AppLaunchContext::NONE)
            {
                error(&app.win, e)
            }
        }),
    ));
    list.append(&menu_item(
        &pop,
        "insert-link-symbolic",
        "Copy magnet link",
        "",
        action(|app, job| {
            WidgetExt::clipboard(&app.win).set_text(&magnet(&job));
            app.notify("Magnet link copied")
        }),
    ));
    list.append(&menu_item(
        &pop,
        "document-save-as-symbolic",
        "Export torrent…",
        "",
        action(App::export),
    ));
    list.append(&gtk::Separator::new(Horizontal));
    let remove = menu_item(
        &pop,
        "user-trash-symbolic",
        "Remove…",
        "Delete",
        action(App::remove),
    );
    remove.add_css_class("danger");
    list.append(&remove);
    pop
}

pub fn pages(p: &Panel, titles: &[&str]) -> gtk::Stack {
    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .transition_duration(160)
        .vhomogeneous(false)
        .vexpand(true)
        .build();
    let tabs = panel(false, 3);
    tabs.set_homogeneous(true);
    tabs.add_css_class("segments");
    let group = gtk::ToggleButton::new();
    for (i, title) in titles.iter().enumerate() {
        let b = if i == 0 {
            group.clone()
        } else {
            let button = gtk::ToggleButton::new();
            button.set_group(Some(&group));
            button
        };
        let text = label(title, "");
        text.set_xalign(0.5);
        text.set_ellipsize(gtk::pango::EllipsizeMode::End);
        b.set_child(Some(&text));
        b.set_tooltip_text(Some(title));
        tabs.append(&b);
        let name = title.to_string();
        let target = stack.downgrade();
        b.connect_toggled(move |b| {
            if b.is_active()
                && let Some(s) = target.upgrade()
                && s.child_by_name(&name).is_some()
            {
                s.set_visible_child_name(&name)
            }
        });
        let button = b.downgrade();
        let title = title.to_string();
        stack.connect_visible_child_name_notify(move |s| {
            if s.visible_child_name().as_deref() == Some(&title)
                && let Some(b) = button.upgrade()
            {
                b.set_active(true)
            }
        });
    }
    group.set_active(true);
    p.append(&tabs);
    let viewport = scroll(&stack);
    viewport.add_css_class("pages");
    viewport.set_min_content_height(128);
    stack.connect_visible_child_notify({
        let weak = viewport.downgrade();
        move |_| {
            if let Some(v) = weak.upgrade() {
                v.vadjustment().set_value(0.)
            }
        }
    });
    p.append(&viewport);
    stack
}
pub fn page(stack: &gtk::Stack, name: &str) -> Panel {
    let v = panel(true, 12);
    v.add_css_class("page");
    stack.add_titled(&v, Some(name), name);
    v
}

// Changing tooltip-text on a mapped widget makes GTK pick under the pointer
// again. Serve the current icon label on demand, including for keyboard queries.
pub struct IconLabel(Rc<Cell<&'static str>>);

impl IconLabel {
    pub fn new(widget: &impl IsA<gtk::Widget>) -> Self {
        let text = Rc::new(Cell::new(""));
        let tip = text.clone();
        widget.set_has_tooltip(true);
        widget.connect_query_tooltip(move |_, _, _, _, tooltip| {
            tooltip.set_text(Some(tip.get()));
            true
        });
        Self(text)
    }

    pub fn update(&self, widget: &impl IsA<gtk::Widget>, text: &'static str) -> bool {
        if self.0.replace(text) == text {
            return false;
        }
        // Icon-only buttons normally get their accessible name from tooltip-text.
        widget
            .as_ref()
            .update_property(&[gtk::accessible::Property::Label(text)]);
        if widget.state_flags().contains(gtk::StateFlags::PRELIGHT) {
            widget.trigger_tooltip_query();
        }
        true
    }
}

/// Shared stroke geometry keeps direction and state legible with any system icon theme.
pub struct StatusIcon {
    pub widget: DrawingArea,
    state: IconLabel,
}
impl StatusIcon {
    pub fn new() -> Self {
        let widget = DrawingArea::builder()
            .content_width(21)
            .content_height(21)
            .valign(gtk::Align::Center)
            .build();
        widget.add_css_class("badge");
        let state = IconLabel::new(&widget);
        let mode = state.0.clone();
        widget.set_draw_func(move |w, c, width, height| {
            c.translate(width as f64 / 2., height as f64 / 2.);
            let color = w.color();
            c.set_source_rgba(
                color.red() as f64,
                color.green() as f64,
                color.blue() as f64,
                1.,
            );
            c.set_line_width(2.1);
            c.set_line_cap(LineCap::Round);
            c.set_line_join(LineJoin::Round);
            match mode.get() {
                "Queued" | "Checking" => {
                    c.arc(0., 0., 8., 0., std::f64::consts::TAU);
                    c.move_to(0., -4.);
                    c.line_to(0., 0.);
                    c.line_to(3., 2.);
                }
                "Error" => {
                    c.move_to(0., -7.);
                    c.line_to(0., 2.);
                    c.move_to(0., 6.);
                    c.line_to(0., 6.5);
                }
                "Paused" => {
                    c.set_line_width(3.2);
                    for x in [-3.5, 3.5] {
                        c.move_to(x, -5.5);
                        c.line_to(x, 5.5);
                    }
                }
                s => {
                    if s == "Seeding" {
                        c.rotate(std::f64::consts::PI)
                    }
                    c.move_to(0., -8.);
                    c.line_to(0., 3.);
                    c.move_to(-5., -1.);
                    c.line_to(0., 4.);
                    c.line_to(5., -1.);
                    c.move_to(-7., 8.);
                    c.line_to(7., 8.);
                }
            }
            let _ = c.stroke();
        });
        Self { widget, state }
    }
    pub fn update(&self, s: &'static str) {
        if !self.state.update(&self.widget, s) {
            return;
        }
        self.widget.set_css_classes(&[
            "badge",
            match s {
                "Paused" | "Queued" => "paused",
                "Seeding" => "seed",
                "Error" => "danger",
                _ => "download",
            },
        ]);
        self.widget.queue_draw();
    }
}

#[cfg(test)]
mod rate_tests {
    use super::*;
    #[test]
    fn history_finishes_interpolation_then_scrolls_by_pixel_until_traffic_resumes() {
        let start = Instant::now();
        let mut samples = HistorySamples::default();
        assert!(samples.push(start, 100, 104));
        let stop = start + RATE_INTERVAL;
        assert!(samples.push(stop, 0, 104));
        assert!(samples.animating(stop + RATE_INTERVAL / 2));
        // At two pixels per second, four zero samples advance one pixel.
        for i in 1..=4 {
            let at = stop + RATE_INTERVAL * i;
            assert_eq!(samples.push(at, 0, 104), i == 4);
            assert!(!samples.animating(at));
        }
        // Resizing to eight pixels per second advances every sample.
        assert!(samples.push(stop + RATE_INTERVAL * 5, 0, 392));
        let resume = stop + RATE_INTERVAL * 6;
        assert!(samples.push(resume, 25, 104));
        assert!(samples.animating(resume));
        assert!(!samples.animating(resume + RATE_INTERVAL));
        assert_eq!(samples.values.len(), 8);
    }

    #[test]
    fn history_rescales_and_stops_after_the_last_nonzero_sample() {
        let start = Instant::now();
        let mut samples = HistorySamples::default();
        assert!(!samples.push(start, 0, 104));
        assert!(samples.push(start + RATE_INTERVAL, 100, 104));
        assert!(samples.push(start + RATE_INTERVAL * 2, 50, 104));
        assert_eq!(samples.peak, 100);
        assert!(samples.push(start + RATE_INTERVAL * 5, 0, 104));
        let later = start + HISTORY + RATE_INTERVAL * 3;
        // All three samples fall in the same pixel. Both scale changes still repaint.
        assert!(samples.push(later - RATE_INTERVAL, 0, 104));
        assert_eq!(samples.peak, 100);
        assert!(samples.push(later, 0, 104));
        assert_eq!(samples.peak, 50);
        assert!(samples.push(later + RATE_INTERVAL, 0, 104));
        assert_eq!(samples.peak, 0);
        assert!(!samples.animating(later + RATE_INTERVAL));
        assert!(!samples.push(later + RATE_INTERVAL * 2, 0, 104));
        assert_eq!(samples.values.len(), 1);
    }

    #[test]
    fn rates_track_real_time_and_expire_when_idle() {
        let start = Instant::now();
        let mut rates = Rates::default();
        assert_eq!(rates.sample(start, [500, 300]), [0, 0]);
        assert_eq!(
            rates.sample(start + RATE_INTERVAL, [625, 550]),
            [1000, 2000]
        );
        assert_eq!(
            rates.sample(start + Duration::from_millis(400), [900, 1100]),
            [1000, 2000]
        );
        assert_eq!(
            rates.sample(start + Duration::from_millis(1150), [900, 1100]),
            [0, 0]
        );
        assert_eq!(
            rates.sample(start + Duration::from_secs(5), [9000, 12000]),
            [0, 0]
        );
    }
}
