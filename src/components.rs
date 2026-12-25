use super::*;
use gtk::{
    DrawingArea,
    cairo::{LineCap, LineJoin, LinearGradient},
};

fn motion(w: &impl IsA<gtk::Widget>) -> bool {
    w.is_mapped() && w.settings().is_gtk_enable_animations()
}
// Use the frame clock only while the value is changing.
fn ease(w: &impl IsA<gtk::Widget>, ms: i64, f: impl Fn(f64) + 'static) {
    if !motion(w) {
        f(1.);
        return;
    }
    let begin = Cell::new(None);
    w.add_tick_callback(move |_, clock| {
        let now = clock.frame_time();
        let start = begin.get().unwrap_or(now);
        begin.set(Some(start));
        let t = ((now - start) as f64 / (ms * 1000) as f64).clamp(0., 1.);
        f(1. - (1. - t).powi(3));
        if t >= 1. {
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
}
pub fn fade(w: &impl IsA<gtk::Widget>) {
    if !motion(w) {
        return;
    }
    let weak = w.downgrade();
    ease(w, 170, move |t| {
        if let Some(w) = weak.upgrade() {
            w.set_opacity(0.35 + 0.65 * t)
        }
    });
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
        let weak = self.widget.downgrade();
        let latest = self.target.clone();
        if prev < 0. || start > end {
            self.widget.set_fraction(end);
            return;
        }
        ease(&self.widget, 360, move |t| {
            if latest.get() == end
                && let Some(bar) = weak.upgrade()
            {
                bar.set_fraction(start + (end - start) * t)
            }
        });
    }
}

pub struct History {
    pub widget: DrawingArea,
    samples: Rc<RefCell<VecDeque<u64>>>,
    phase: Rc<Cell<f64>>,
}
impl History {
    pub fn new(download: bool) -> Self {
        let widget = DrawingArea::new();
        widget.set_content_height(44);
        flex(&widget);
        let phase = Rc::new(Cell::new(1.));
        let offset = phase.clone();
        let samples = Rc::new(RefCell::new(VecDeque::from(vec![0u64; 49])));
        let values = samples.clone();
        widget.set_tooltip_text(Some("Transfer speed over the last 48 seconds"));
        widget.set_draw_func(move |_, c, w, h| {
            let s = values.borrow();
            let peak = s.iter().copied().max().unwrap_or(0);
            let width = w as f64;
            let height = h as f64;
            if peak == 0 {
                c.set_source_rgba(0.64, 0.68, 0.90, 0.26);
                c.set_line_width(1.5);
                c.set_dash(&[2., 4.], 0.);
                c.move_to(0., height - 3.);
                c.line_to(width, height - 3.);
                let _ = c.stroke();
                return;
            }
            let (r, g, b) = if download {
                (0.42, 0.91, 0.78)
            } else {
                (1., 0.60, 0.55)
            };
            let dx = (width - 8.) / 47.;
            let step = offset.get();
            let y = |j: usize| height - 4. - (height - 9.) * s[j] as f64 / peak as f64;
            let x = |j: usize| 4. + (j as f64 - step) * dx;
            let mut py = y(0);
            c.move_to(x(0), py);
            for j in 1..49 {
                let mid = x(j) - dx / 2.;
                let next = y(j);
                c.curve_to(mid, py, mid, next, x(j), next);
                py = next;
            }
            c.set_line_width(2.);
            c.set_line_cap(LineCap::Round);
            c.set_line_join(LineJoin::Round);
            c.set_source_rgb(r, g, b);
            let _ = c.stroke_preserve();
            c.line_to(x(48), height);
            c.line_to(x(0), height);
            c.close_path();
            let fill = LinearGradient::new(0., 0., 0., height);
            fill.add_color_stop_rgba(0., r, g, b, 0.30);
            fill.add_color_stop_rgba(1., r, g, b, 0.01);
            let _ = c.set_source(&fill);
            let _ = c.fill();
            c.arc(x(48), py, 3., 0., std::f64::consts::TAU);
            c.set_source_rgb(r, g, b);
            let _ = c.fill();
        });
        Self {
            widget,
            samples,
            phase,
        }
    }
    pub fn push(&self, value: u64) {
        let mut samples = self.samples.borrow_mut();
        if value == 0 && samples.iter().all(|v| *v == 0) {
            return;
        }
        samples.pop_front();
        samples.push_back(value);
        drop(samples);
        let phase = self.phase.clone();
        let weak = self.widget.downgrade();
        ease(&self.widget, 440, move |t| {
            phase.set(t);
            if let Some(g) = weak.upgrade() {
                g.queue_draw()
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
    let pop = popover.downgrade();
    let b = button("", move || {
        if let Some(p) = pop.upgrade() {
            p.popdown()
        }
        run()
    });
    b.add_css_class("menuitem");
    let line = panel(false, 12);
    line.append(&gtk::Image::from_icon_name(icon));
    let l = label(text, "");
    flex(&l);
    line.append(&l);
    if !key.is_empty() {
        line.append(&label(key, "dim"))
    }
    b.set_child(Some(&line));
    b
}
pub fn transfer_menu(a: &Ui, h: &Job) -> gtk::MenuButton {
    let menu = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .tooltip_text("Transfer actions")
        .valign(gtk::Align::Center)
        .build();
    menu.add_css_class("more");
    let pop = gtk::Popover::new();
    pop.set_has_arrow(false);
    pop.set_halign(gtk::Align::End);
    let list = panel(true, 2);
    list.set_width_request(215);
    pop.set_child(Some(&list));
    menu.set_popover(Some(&pop));
    let app = a.clone();
    let job = h.clone();
    list.append(&menu_item(
        &pop,
        "dialog-information-symbolic",
        "Details & files",
        "Enter",
        move || app.details(job.clone()),
    ));
    let app = a.clone();
    let job = h.clone();
    let toggle = menu_item(
        &pop,
        "media-playback-pause-symbolic",
        "Pause",
        "Space",
        move || app.toggle(job.clone()),
    );
    list.append(&toggle);
    let job = h.clone();
    let app = a.clone();
    pop.connect_show(move |_| {
        let queued = app
            .cfg
            .borrow()
            .queue
            .contains(&job.info_hash().as_string());
        let (text, icon) = if queued {
            ("Leave queue", "media-playback-stop-symbolic")
        } else if job.is_paused() {
            ("Resume", "media-playback-start-symbolic")
        } else {
            ("Pause", "media-playback-pause-symbolic")
        };
        let line = toggle.child().unwrap();
        let image = line
            .first_child()
            .unwrap()
            .downcast::<gtk::Image>()
            .unwrap();
        image.set_icon_name(Some(icon));
        image
            .next_sibling()
            .unwrap()
            .downcast::<Label>()
            .unwrap()
            .set_label(text);
    });
    let uri = gio::File::for_path(h.output_folder()).uri();
    let win = a.win.clone();
    list.append(&menu_item(
        &pop,
        "folder-open-symbolic",
        "Open folder",
        "",
        move || {
            if let Err(e) = gio::AppInfo::launch_default_for_uri(&uri, gio::AppLaunchContext::NONE)
            {
                error(&win, e)
            }
        },
    ));
    let app = a.clone();
    let job = h.clone();
    list.append(&menu_item(
        &pop,
        "insert-link-symbolic",
        "Copy magnet link",
        "",
        move || {
            gdk::Display::default()
                .unwrap()
                .clipboard()
                .set_text(&magnet(&job));
            app.notify("Magnet link copied")
        },
    ));
    let app = a.clone();
    let job = h.clone();
    list.append(&menu_item(
        &pop,
        "document-save-as-symbolic",
        "Export torrent…",
        "",
        move || app.export(job.clone()),
    ));
    list.append(&gtk::Separator::new(Horizontal));
    let app = a.clone();
    let job = h.clone();
    let remove = menu_item(
        &pop,
        "user-trash-symbolic",
        "Remove…",
        "Delete",
        move || app.remove(job.clone()),
    );
    remove.add_css_class("danger");
    list.append(&remove);
    menu
}

pub fn pages(p: &Panel, titles: &[&str]) -> gtk::Stack {
    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::SlideLeftRight)
        .transition_duration(190)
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

/// Shared stroke geometry keeps direction and state legible with any system icon theme.
pub struct StatusIcon {
    pub widget: DrawingArea,
    state: Rc<Cell<&'static str>>,
}
impl StatusIcon {
    pub fn new() -> Self {
        let widget = DrawingArea::builder()
            .content_width(21)
            .content_height(21)
            .valign(gtk::Align::Center)
            .build();
        widget.add_css_class("badge");
        let state = Rc::new(Cell::new(""));
        let mode = state.clone();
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
        if self.state.replace(s) == s {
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
        self.widget.set_tooltip_text(Some(s));
        self.widget.queue_draw();
        fade(&self.widget)
    }
}
