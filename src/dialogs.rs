use super::*;
mod peers;
use gtk::{CheckButton, Entry};
use std::cell::OnceCell;

fn dialog(a: &App, title: &str, width: i32) -> (Window, Panel) {
    let w = Window::builder()
        .transient_for(&a.win)
        .modal(true)
        .destroy_with_parent(true)
        .title(title)
        .default_width(width.min(a.win.width().max(280)))
        .build();
    w.add_css_class("flow");
    let p = panel(true, 12);
    pad(&p, if w.default_width() < 480 { 12 } else { 20 });
    let view = gtk::ScrolledWindow::builder()
        .child(&p)
        .propagate_natural_height(true)
        .max_content_height(a.win.height().max(200))
        .build();
    let shell = gtk::Overlay::new();
    shell.set_child(Some(&view));
    let sensor = gtk::DrawingArea::new();
    sensor.set_can_target(false);
    shell.add_overlay(&sensor);
    let content = p.clone();
    let layout = Cell::new(None);
    sensor.connect_resize(move |_, width, _| {
        let compact = width < 490;
        let icon_actions = width < 600;
        let inset = if width < 480 { 12 } else { 20 };
        let slim = width < 440;
        let next = Some((compact, icon_actions, inset, slim));
        if layout.replace(next) == next {
            return;
        }
        pad(&content, inset);
        if let Some(actions) = content
            .last_child()
            .filter(|w| w.has_css_class("detail-actions"))
        {
            let mut action = actions.first_child();
            while let Some(button) = action {
                action = button.next_sibling();
                if let Some(stack) = button.first_child().and_downcast::<gtk::Stack>() {
                    stack.set_visible_child_name(if icon_actions { "icon" } else { "title" });
                }
            }
        }
        fn adapt(p: &Panel, compact: bool, slim: bool) {
            if p.has_css_class("page") {
                p.set_spacing(if compact {
                    7
                } else if p.has_css_class("network") {
                    9
                } else {
                    12
                })
            }
            let mut next = p.first_child();
            while let Some(child) = next {
                next = child.next_sibling();
                if let Some(line) = child.downcast_ref::<Panel>()
                    && line.has_css_class("adaptive")
                {
                    line.set_spacing(if compact { 5 } else { 8 });
                    line.set_orientation(if compact { Vertical } else { Horizontal });
                }
                if let Some(group) = child.downcast_ref::<Panel>()
                    && group.has_css_class("form-group")
                {
                    adapt(group, compact, slim);
                }
                if let Some(l) = child.downcast_ref::<Label>()
                    && l.ellipsize() == gtk::pango::EllipsizeMode::None
                {
                    l.set_wrap(true);
                }
                if child.has_css_class("segments") {
                    if slim {
                        child.add_css_class("slim")
                    } else {
                        child.remove_css_class("slim")
                    }
                }
                if child.has_css_class("pages")
                    && let Some(viewport) = child.first_child()
                    && let Some(inner) = viewport.first_child()
                    && let Some(stack) = inner.downcast_ref::<gtk::Stack>()
                {
                    let mut next = stack.first_child();
                    while let Some(c) = next {
                        next = c.next_sibling();
                        if let Some(page) = c.downcast_ref::<Panel>() {
                            adapt(page, compact, slim)
                        }
                    }
                }
            }
        }
        adapt(&content, compact, slim);
    });
    w.set_child(Some(&shell));
    let head = gtk::HeaderBar::new();
    head.set_title_widget(Some(&label(title, "heading")));
    head.set_decoration_layout(Some(":close"));
    w.set_titlebar(Some(&head));
    p.add_css_class("dialog-content");
    let keys = gtk::EventControllerKey::new();
    let weak = w.downgrade();
    keys.connect_key_pressed(move |_, k, _, mods| {
        let Some(w) = weak.upgrade() else {
            return glib::Propagation::Proceed;
        };
        if k == gdk::Key::Escape && w.is_deletable() {
            w.close();
            return glib::Propagation::Stop;
        }
        if matches!(k, gdk::Key::Return | gdk::Key::KP_Enter)
            && mods.contains(gdk::ModifierType::CONTROL_MASK)
            && let Some(b) = w.default_widget().and_downcast::<Button>()
            && b.is_sensitive()
        {
            b.emit_clicked();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    w.add_controller(keys);
    w.connect_close_request(|w| {
        w.set_default_widget(gtk::Widget::NONE);
        gtk::prelude::GtkWindowExt::set_focus(w, gtk::Widget::NONE);
        w.set_child(gtk::Widget::NONE);
        glib::Propagation::Proceed
    });
    (w, p)
}
fn form_group(page: &Panel) -> Panel {
    let group = panel(true, 8);
    group.add_css_class("form-group");
    page.append(&group);
    group
}

// GTK measures the initial dialog before the first resize callback. Choose
// the same orientation up front so stacked buttons fit the initial height.
fn input_row(w: &Window, p: &Panel) -> Panel {
    let compact = w.default_width() < 490;
    let row = panel(compact, if compact { 5 } else { 8 });
    row.add_css_class("adaptive");
    p.append(&row);
    row
}

fn detail_action(row: &Panel, text: &str, icon: &str) -> (Button, Label, gtk::Image) {
    let button = Button::new();
    button.set_tooltip_text(Some(text));
    let stack = gtk::Stack::builder().hhomogeneous(false).build();
    let title = label(text, "");
    title.set_xalign(0.5);
    let image = gtk::Image::from_icon_name(icon);
    stack.add_named(&title, Some("title"));
    stack.add_named(&image, Some("icon"));
    button.set_child(Some(&stack));
    row.append(&button);
    (button, title, image)
}
fn input(p: &Panel, title: &str, text: &str) -> Entry {
    let e = Entry::new();
    if !title.is_empty() {
        let heading = label(title, "dim");
        heading.set_mnemonic_widget(Some(&e));
        p.append(&heading)
    }
    e.set_text(text);
    flex(&e);
    p.append(&e);
    e
}
fn check(p: &Panel, s: &str, on: bool) -> CheckButton {
    let b = CheckButton::new();
    if !s.is_empty() {
        let l = label(s, "");
        l.set_wrap(true);
        b.set_child(Some(&l));
    }
    b.set_active(on);
    p.append(&b);
    b
}
fn browse(w: &Window, p: &Panel, e: &Entry, folder: bool) {
    let w = w.downgrade();
    let e = e.clone();
    p.append(&button(
        if folder { "Folder…" } else { "File…" },
        move || {
            let Some(w) = w.upgrade() else { return };
            let e = e.clone();
            glib::spawn_future_local(async move {
                let d = gtk::FileDialog::new();
                let result = if folder {
                    d.select_folder_future(Some(&w)).await
                } else {
                    d.open_future(Some(&w)).await
                };
                if let Ok(f) = result
                    && let Some(path) = f.path()
                {
                    e.set_text(&path.display().to_string())
                }
            });
        },
    ));
}
fn action(w: &Window, p: &Panel, text: &str, f: impl Fn(&Window, &Button) + 'static) -> Button {
    let b = Button::with_label(text);
    b.add_css_class("accent");
    b.add_css_class("suggested-action");
    w.set_default_widget(Some(&b));
    b.set_tooltip_text(Some("Ctrl+Enter"));
    let w = w.downgrade();
    b.connect_clicked(move |b| {
        if let Some(w) = w.upgrade() {
            f(&w, b)
        }
    });
    p.append(&b);
    b
}

mod file_model;
use file_model::FileModel;

#[derive(Clone)]
struct FileList {
    selection: FileModel,
    lengths: Rc<Vec<u64>>,
    progress: Option<Rc<FileProgress>>,
}

// Keep progress separate from the names model. Replacing rows to change the
// percentage would also reset checkboxes and the user's keyboard position.
struct FileProgress {
    bytes: RefCell<Vec<u64>>,
    rows: RefCell<Vec<(glib::WeakRef<gtk::ListItem>, glib::WeakRef<Label>)>>,
}

impl FileProgress {
    fn render(&self, label: &Label, index: usize, len: u64) {
        let done = self.bytes.borrow().get(index).copied().unwrap_or_default();
        let percent = if done >= len {
            100
        } else {
            (100. * done as f64 / len as f64) as u32
        };
        let text = format!("{percent}%");
        if label.label() != text {
            label.set_label(&text);
        }
    }
}

impl FileList {
    fn new(
        p: &Panel,
        lengths: Vec<u64>,
        only: Option<&[usize]>,
        name: impl Fn(usize) -> String + 'static,
        progress: Option<Vec<u64>>,
    ) -> Self {
        let lengths = Rc::new(lengths);
        let count = lengths.len() as u32;
        let selection = FileModel::new(count, name);
        if let Some(indices) = only {
            let selected = gtk::Bitset::new_empty();
            for &i in indices {
                if i < lengths.len() {
                    selected.add(i as u32);
                }
            }
            selection.set_selection(&selected, &gtk::Bitset::new_range(0, count));
        } else {
            selection.select_all();
        }

        let top = panel(false, 6);
        let unit = if count == 1 { "file" } else { "files" };
        let title = label("", "dim");
        title.set_wrap(true);
        let update = {
            let title = title.downgrade();
            move |model: &FileModel, _, _| {
                if let Some(title) = title.upgrade() {
                    let n = model.selection().size();
                    title.set_label(&if n == 0 {
                        "No files selected".to_owned()
                    } else if n == u64::from(count) {
                        format!("{count} {unit} selected")
                    } else {
                        format!("{n} of {count} {unit} selected")
                    });
                }
            }
        };
        update(&selection, 0, 0);
        selection.connect_selection_changed(update);
        flex(&title);
        top.append(&title);
        for (text, state) in [("All", true), ("None", false)] {
            let selection = selection.clone();
            top.append(&button(text, move || {
                if state {
                    selection.select_all();
                } else {
                    selection.unselect_all();
                }
            }));
        }
        p.append(&top);

        let progress = progress.map(|bytes| {
            Rc::new(FileProgress {
                bytes: RefCell::new(bytes),
                rows: RefCell::default(),
            })
        });
        let files = Self {
            selection,
            lengths,
            progress,
        };
        let sc = scroll(&files.view());
        sc.add_css_class("filebox");
        sc.set_min_content_height((count.min(4) as i32 * 36).max(56));
        p.append(&sc);
        files
    }

    // ListView recycles rows. Keep selection in the model, including off-screen files.
    fn view(&self) -> gtk::ListView {
        let factory = gtk::SignalListItemFactory::new();
        let model = self.selection.clone();
        let sizes = self.lengths.clone();
        let progress = self.progress.clone();
        factory.connect_setup(move |_, obj| {
            let item = obj.downcast_ref::<gtk::ListItem>().unwrap();
            item.set_selectable(false);
            item.set_activatable(false);
            let line = panel(false, 10);
            let percent = progress.as_ref().map(|progress| {
                let l = label("", "dim");
                l.set_width_chars(5);
                l.set_xalign(1.);
                line.append(&l);
                progress
                    .rows
                    .borrow_mut()
                    .push((item.downgrade(), l.downgrade()));
                (progress.clone(), l)
            });
            let name = label("", "");
            clip(&name);
            let bytes = label("", "dim");
            line.append(&name);
            line.append(&bytes);
            let check = CheckButton::new();
            check.set_child(Some(&line));
            item.set_child(Some(&check));
            let sizes = sizes.clone();
            item.connect_item_notify(move |item| {
                if let Some(file) = item.item().and_downcast::<gtk::StringObject>() {
                    let path = file.string();
                    name.set_label(&path);
                    name.set_tooltip_text(Some(&path));
                    let index = item.position() as usize;
                    bytes.set_label(&size(sizes[index]));
                    if let Some((progress, label)) = &percent {
                        progress.render(label, index, sizes[index]);
                    }
                }
            });
            item.bind_property("selected", &check, "active")
                .sync_create()
                .build();
            let model = model.clone();
            let weak = item.downgrade();
            check.connect_toggled(move |check| {
                let Some(item) = weak.upgrade() else { return };
                if item.is_selected() == check.is_active() {
                    return;
                }
                if check.is_active() {
                    model.select_item(item.position(), false);
                } else {
                    model.unselect_item(item.position());
                }
            });
        });
        gtk::ListView::new(Some(self.selection.clone()), Some(factory))
    }

    fn update_progress(&self, bytes: Vec<u64>) {
        let Some(progress) = &self.progress else {
            return;
        };
        progress.bytes.replace(bytes);
        progress.rows.borrow_mut().retain(|(item, label)| {
            let (Some(item), Some(label)) = (item.upgrade(), label.upgrade()) else {
                return false;
            };
            let index = item.position() as usize;
            if let Some(&len) = self.lengths.get(index) {
                progress.render(&label, index, len);
            }
            true
        });
    }

    fn selected(&self) -> Vec<usize> {
        let selected = self.selection.selection();
        (0..self.lengths.len())
            .filter(|&i| selected.contains(i as u32))
            .collect()
    }

    fn bind_total(&self, button: &Button) {
        let sizes = self.lengths.clone();
        let total = Cell::new(0);
        let button = button.downgrade();
        let update = move |model: &FileModel, start: u32, count: u32| {
            let Some(button) = button.upgrade() else {
                return;
            };
            let bytes = if count == 1 {
                let len = sizes[start as usize];
                if model.is_selected(start) {
                    total.get() + len
                } else {
                    total.get() - len
                }
            } else {
                let selected = model.selection();
                if selected.is_empty() {
                    0
                } else if selected.size() == sizes.len() as u64 {
                    sizes.iter().sum()
                } else {
                    sizes
                        .iter()
                        .enumerate()
                        .filter_map(|(i, len)| selected.contains(i as u32).then_some(*len))
                        .sum()
                }
            };
            total.set(bytes);
            button.set_label(&format!("Add transfer   ·   {}", size(bytes)));
            button.set_sensitive(bytes > 0);
        };
        update(&self.selection, 0, 0);
        self.selection.connect_selection_changed(update);
    }
}

fn file_selection_changed(current: Option<Vec<usize>>, selected: &[usize], count: usize) -> bool {
    let Some(mut current) = current else {
        return !selected.iter().copied().eq(0..count);
    };
    if current.len() != selected.len() {
        return true;
    }
    // FileList::selected visits each file in order. librqbit stores updates in HashSet order.
    current.sort_unstable();
    current != selected
}

enum Operation {
    Review,
    Commit,
}

fn submit<T: Send + 'static>(
    w: &Window,
    b: &Button,
    operation: Operation,
    task: impl Future<Output = Result<T>> + Send + 'static,
    done: impl FnOnce(T) + 'static,
) {
    let w = w.clone();
    let b = b.clone();
    let text = b.label();
    b.set_sensitive(false);
    let spinner = gtk::Spinner::new();
    spinner.start();
    let line = panel(false, 10);
    line.set_halign(gtk::Align::Center);
    line.append(&spinner);
    line.append(&label("Working…", ""));
    b.set_child(Some(&line));
    let task = tokio::spawn(task);
    // Keep file selection and destination stable while the submitted values are in use.
    let content = w.child().unwrap();
    content.set_sensitive(false);
    let cancel = match operation {
        Operation::Review => {
            let handle = task.abort_handle();
            Some(w.connect_close_request(move |_| {
                handle.abort();
                glib::Propagation::Proceed
            }))
        }
        Operation::Commit => {
            w.set_deletable(false);
            None
        }
    };
    glib::spawn_future_local(async move {
        let res = task.await.map_err(anyhow::Error::from).and_then(|r| r);
        if let Some(handler) = cancel {
            w.disconnect(handler);
        }
        w.set_deletable(true);
        if !w.is_visible() {
            return;
        }
        match res {
            Ok(v) => {
                w.close();
                done(v)
            }
            Err(e) => {
                content.set_sensitive(true);
                b.set_sensitive(true);
                b.set_label(text.as_deref().unwrap_or("Retry"));
                error(&w, format!("{e:#}"))
            }
        }
    });
}
impl App {
    pub fn export(self: &Ui, h: Job) {
        let app = self.clone();
        glib::spawn_future_local(async move {
            let d = gtk::FileDialog::new();
            d.set_initial_name(Some(&format!(
                "{}.torrent",
                h.name()
                    .unwrap_or_else(|| h.info_hash().as_string())
                    .replace('/', "_")
            )));
            if let Ok(file) = d.save_future(Some(&app.win)).await
                && let Some(meta) = h.metadata.load_full()
            {
                app.session.require_grace();
                match file
                    .replace_contents_future(
                        meta.torrent_bytes.clone(),
                        None,
                        false,
                        gio::FileCreateFlags::NONE,
                    )
                    .await
                {
                    Ok(_) => app.notify("Torrent exported"),
                    Err((_, e)) => error(&app.win, e),
                }
            }
        });
    }
    pub fn pick_file(self: &Ui) {
        let a = self.clone();
        glib::spawn_future_local(async move {
            let filter = gtk::FileFilter::new();
            filter.add_pattern("*.torrent");
            filter.set_name(Some("BitTorrent files"));
            let d = gtk::FileDialog::new();
            d.set_title("Open torrent file");
            d.set_default_filter(Some(&filter));
            match d.open_future(Some(&a.win)).await {
                Ok(file) => match file.path() {
                    Some(path) => a.add_dialog(path.display().to_string()),
                    None => error(&a.win, "Choose a torrent file saved on this computer."),
                },
                Err(e)
                    if e.matches(gtk::DialogError::Dismissed)
                        || e.matches(gtk::DialogError::Cancelled)
                        || e.matches(gio::IOErrorEnum::Cancelled) => {}
                Err(e) => error(
                    &a.win,
                    format!(
                        "Could not open the file chooser.\n{e}\n\nYou can drag a torrent file into Flow or paste its path using Ctrl+N."
                    ),
                ),
            }
        });
    }
    pub fn add_dialog(self: &Ui, src: String) {
        if is_magnet(src.trim()) {
            if let Err(e) = self.lookup(src.trim().to_owned(), false) {
                error(&self.win, e)
            }
            return;
        }
        self.source_dialog(src, true, false)
    }

    pub fn source_dialog(self: &Ui, src: String, auto: bool, review: bool) {
        let (w, p) = dialog(self, "Add transfer", 600);
        let prompt = label("Magnet link, info hash, torrent URL or local file", "dim");
        p.append(&prompt);
        let row = input_row(&w, &p);
        let e = input(&row, "", src.trim());
        prompt.set_mnemonic_widget(Some(&e));
        e.set_activates_default(true);
        browse(&w, &row, &e, false);
        let tracker = input(&p, "Additional tracker (optional)", "");
        tracker.set_activates_default(true);
        tracker.set_placeholder_text(Some("https://… or udp://…"));
        let heading = tracker.prev_sibling().unwrap();
        let extra = tracker.clone();
        let a = self.clone();
        let preview = check(&p, "Choose files and destination before starting", review);
        let review_first = preview.clone();
        let entry = e.clone();
        let b = action(&w, &p, "Review files", move |w, b| {
            let a = a.clone();
            let mut src = entry.text().trim().to_owned();
            if is_magnet(&src) {
                let t = tracker.text();
                let t = t.trim();
                if !t.is_empty() {
                    if !url::Url::parse(t).is_ok_and(|u| {
                        u.has_host() && matches!(u.scheme(), "http" | "https" | "udp")
                    }) {
                        error(w, "Enter a valid HTTP, HTTPS or UDP tracker URL");
                        return;
                    }
                    if !src.starts_with("magnet:") {
                        src = format!("magnet:?xt=urn:btih:{src}")
                    }
                    let Ok(mut link) = url::Url::parse(&src) else {
                        error(w, "Invalid magnet link");
                        return;
                    };
                    link.query_pairs_mut().append_pair("tr", t);
                    src = link.to_string();
                }
                match a.lookup(src, review_first.is_active()) {
                    Ok(()) => w.close(),
                    Err(e) => error(w, e),
                }
                return;
            }
            submit(
                w,
                b,
                Operation::Review,
                inspect(a.session.for_task(), src),
                move |r| a.review(Arc::new(r)),
            );
        });
        let update = {
            let b = b.downgrade();
            let preview = preview.downgrade();
            let window = w.downgrade();
            move |entry: &Entry| {
                let (Some(b), Some(preview)) = (b.upgrade(), preview.upgrade()) else {
                    return;
                };
                let text = entry.text();
                b.set_sensitive(!text.trim().is_empty());
                let magnet = is_magnet(text.trim());
                let changed = magnet != preview.is_visible();
                extra.set_visible(magnet);
                heading.set_visible(magnet);
                preview.set_visible(magnet);
                b.set_label(if magnet && !preview.is_active() {
                    "Add transfer"
                } else {
                    "Review files"
                });
                // The optional fields appear after a magnet is typed or pasted.
                // Grow the dialog to fit them without shrinking a user-sized window.
                if changed
                    && magnet
                    && let Some(w) = window.upgrade().filter(|w| w.is_mapped())
                {
                    let natural = w.measure(Vertical, w.width()).1;
                    if natural > w.height() {
                        w.set_default_height(natural);
                    }
                }
            }
        };
        update(&e);
        let refresh = update.clone();
        let field = e.downgrade();
        preview.connect_toggled(move |_| {
            if let Some(entry) = field.upgrade() {
                refresh(&entry);
            }
        });
        e.connect_changed(update);
        gtk::prelude::GtkWindowExt::set_focus(&w, Some(&e));
        w.present();
        if auto && !src.trim().is_empty() {
            b.emit_clicked()
        }
    }
    pub fn review(self: &Ui, r: Arc<librqbit::ListOnlyResponse>) {
        let (w, p) = dialog(self, "Review transfer", 640);
        let name = r.info.name().unwrap_or_default().into_owned();
        let t = label(&name, "title");
        t.set_tooltip_text(Some(&name));
        clip(&t);
        p.append(&t);
        let path = default_destination(self.cfg.borrow().folder.clone(), &r);
        let save_in = label("Save files in", "dim");
        p.append(&save_in);
        let line = input_row(&w, &p);
        let dest = input(&line, "", &path.display().to_string());
        save_in.set_mnemonic_widget(Some(&dest));
        browse(&w, &line, &dest, true);
        let source = r.clone();
        let files = FileList::new(
            &p,
            r.info.iter_file_lengths().collect(),
            r.only_files.as_deref(),
            move |i| {
                source
                    .info
                    .iter_file_details()
                    .nth(i)
                    .unwrap()
                    .filename
                    .to_pathbuf()
                    .display()
                    .to_string()
            },
            None,
        );
        let tag = input(&p, "", "");
        tag.set_placeholder_text(Some("Category or tags (optional)"));
        let paused = check(&p, "Start paused", false);
        let reuse = check(
            &p,
            "Recheck existing files and replace mismatched pieces",
            false,
        );
        let a = self.clone();
        let selection = files.clone();
        let add_button = action(&w, &p, "Add transfer", move |w, b| {
            // Reserve slots only after the add completes. Concurrent imports
            // must not both claim the same free slot while preparing files.
            let queue = !paused.is_active() && a.cfg.borrow().slots > 0;
            let a = a.clone();
            let tag = tag.text().trim().to_string();
            submit(
                w,
                b,
                Operation::Commit,
                add(
                    a.session.for_task(),
                    r.clone(),
                    PathBuf::from(dest.text().as_str()),
                    selection.selected(),
                    paused.is_active() || queue,
                    reuse.is_active(),
                ),
                move |h| {
                    let key = h.info_hash().as_string();
                    a.change(|c| {
                        if queue {
                            c.queue.push(key.clone())
                        }
                        if !tag.is_empty() {
                            c.tags.insert(key, tag);
                        }
                    });
                    a.refresh(true);
                },
            );
        });
        files.bind_total(&add_button);
        w.present();
    }
    pub fn remove(self: &Ui, h: Job) {
        let d = gtk::AlertDialog::builder()
            .message(format!("Remove {}?", h.name().unwrap_or_default()))
            .detail("Removing keeps your files. Deleting permanently removes all files listed by the torrent, including any existing files you reused.")
            .cancel_button(0)
            .default_button(0)
            .build();
        d.set_buttons(&["Cancel", "Remove", "Delete files"]);
        let a = self.clone();
        glib::spawn_future_local(async move {
            if let Ok(choice @ (1 | 2)) = d.choose_future(Some(&a.win)).await {
                let key = h.info_hash().as_string();
                let s = a.session.for_task();
                let app = a.clone();
                work(
                    &a.win,
                    async move { s.delete(h.id().into(), choice == 2).await },
                    move |_| {
                        app.change(|c| {
                            c.tags.remove(&key);
                            c.opentrackr.remove(&key);
                            c.queue.retain(|k| k != &key);
                        });
                        app.refresh(true);
                    },
                );
            }
        });
    }
    pub fn details(self: &Ui, h: Job) {
        let (w, p) = dialog(self, "Transfer details", 710);
        w.set_default_height(525.min(self.win.height()));
        let title = label(
            &h.name().unwrap_or_else(|| h.info_hash().as_string()),
            "title",
        );
        title.set_tooltip_text(Some(&title.text()));
        clip(&title);
        p.append(&title);
        let stack = pages(&p, &["Overview", "Files", "Peers", "Trackers"]);
        let page = |name: &str| components::page(&stack, name);
        let info = page("Overview");
        let metadata = form_group(&info);
        let key = h.info_hash().as_string();
        for (name, value) in [
            ("Info hash", key.clone()),
            ("Location", h.output_folder().display().to_string()),
        ] {
            metadata.append(&label(name, "dim"));
            let l = label(&value, "");
            l.set_selectable(true);
            l.set_wrap(true);
            l.set_wrap_mode(gtk::pango::WrapMode::Char);
            metadata.append(&l)
        }
        let status = label("", "");
        status.set_wrap(true);
        status.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        metadata.append(&gtk::Separator::new(Horizontal));
        metadata.append(&status);
        let tag = input(
            &info,
            "Category or tags",
            self.cfg
                .borrow()
                .tags
                .get(&key)
                .map(String::as_str)
                .unwrap_or(""),
        );
        let content = page("Files");
        let files = Rc::new(OnceCell::new());
        let file_list = files.clone();
        let job = h.clone();
        content.connect_map(move |content| {
            if file_list.get().is_some() {
                return;
            }
            let Some(meta) = job.metadata.load_full() else {
                return;
            };
            file_list.get_or_init(|| {
                FileList::new(
                    content,
                    meta.file_infos.iter().map(|f| f.len).collect(),
                    job.only_files().as_deref(),
                    move |i| {
                        let f = &meta.file_infos[i];
                        f.relative_filename.display().to_string()
                    },
                    Some(job.stats().file_progress),
                )
            });
        });
        let file_list = files.clone();
        let update_peers = peers::peer_page(&page("Peers"));
        let trackers = page("Trackers");
        let mut urls: Vec<_> = h.shared().trackers.iter().map(|u| u.as_str()).collect();
        urls.sort_unstable();
        let tr = label(&urls.join("\n"), "");
        tr.set_selectable(true);
        tr.set_wrap(true);
        tr.set_wrap_mode(gtk::pango::WrapMode::Char);
        tr.set_valign(gtk::Align::Start);
        if tr.text().is_empty() {
            tr.set_label("The original torrent has no trackers.")
        }
        trackers.append(&scroll(&tr));
        let extra = self.public_tracker_control(&w, &trackers, &h);
        let job = h.clone();
        let refresh = move |stack: &gtk::Stack| match stack.visible_child_name().as_deref() {
            Some("Overview") => {
                let st = summary_stats(&job);
                use librqbit::TorrentStatsState as State;
                let state = match st.state {
                    State::Initializing { .. } => "Checking",
                    State::Live if st.finished => "Seeding",
                    State::Live
                        if st
                            .live
                            .as_ref()
                            .is_some_and(|l| l.download_speed.as_bytes() > 0) =>
                    {
                        "Downloading"
                    }
                    State::Live
                        if st
                            .live
                            .as_ref()
                            .is_some_and(|l| l.snapshot.peer_stats.live > 0) =>
                    {
                        "Waiting for data"
                    }
                    State::Live => "Finding peers",
                    State::Paused => "Paused",
                    State::Error => "Error",
                };
                let progress = format!(
                    "{state}  ·  {} of {}",
                    size(st.progress_bytes),
                    size(st.total_bytes)
                );
                let uploaded = size(st.uploaded_bytes);
                let summary = if let Some(error) = st.error {
                    format!("{progress}\n{error}")
                } else if let Some(live) = st.live {
                    let peers = &live.snapshot.peer_stats;
                    let unit = if peers.live_seeders == 1 {
                        "seeder"
                    } else {
                        "seeders"
                    };
                    format!(
                        "{progress}\n{} received  ·  {uploaded} uploaded\n{} connected  ·  {} connecting  ·  {} {unit}",
                        size(live.snapshot.fetched_bytes),
                        peers.live,
                        peers.connecting,
                        peers.live_seeders
                    )
                } else {
                    format!("{progress}\n{uploaded} uploaded")
                };
                if status.label() != summary {
                    status.set_label(&summary);
                }
            }
            Some("Files") => {
                if let Some(list) = file_list.get() {
                    list.update_progress(job.stats().file_progress);
                }
            }
            Some("Trackers") => {
                if let Some(update) = &extra {
                    update();
                }
            }
            Some("Peers") => update_peers(&job),
            _ => {}
        };
        refresh(&stack);
        stack.connect_visible_child_name_notify(refresh.clone());
        let weak = stack.downgrade();
        glib::timeout_add_seconds_local(1, move || {
            let Some(stack) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if stack.is_mapped() {
                refresh(&stack);
            }
            glib::ControlFlow::Continue
        });
        let row = panel(false, 6);
        row.add_css_class("detail-actions");
        p.append(&row);
        let job = h.clone();
        let a = self.clone();
        let win = w.clone();
        let (remove, _, _) = detail_action(&row, "Remove", "user-trash-symbolic");
        remove.connect_clicked(move |_| {
            win.close();
            a.remove(job.clone())
        });
        remove.add_css_class("danger");
        let uri = gio::File::for_path(h.output_folder()).uri();
        let win = w.clone();
        let (open, _, _) = detail_action(&row, "Open folder", "folder-open-symbolic");
        open.connect_clicked(move |_| {
            if let Err(e) = gio::AppInfo::launch_default_for_uri(&uri, gio::AppLaunchContext::NONE)
            {
                error(&win, e)
            }
        });
        let link = magnet(&h);
        let (copy, title, image) = detail_action(&row, "Copy magnet", "insert-link-symbolic");
        title.set_width_chars(12);
        copy.connect_clicked(move |b| {
            WidgetExt::clipboard(b).set_text(&link);
            title.set_label("Copied");
            image.set_icon_name(Some("object-select-symbolic"));
            let title = title.clone();
            let image = image.clone();
            glib::timeout_add_seconds_local_once(2, move || {
                title.set_label("Copy magnet");
                image.set_icon_name(Some("insert-link-symbolic"));
            });
        });
        if self.cfg.borrow().queue.contains(&key) {
            let a = self.clone();
            let k = key.clone();
            let win = w.clone();
            let (first, _, _) = detail_action(&row, "Queue first", "go-top-symbolic");
            first.connect_clicked(move |_| {
                // The queue may have changed while the dialog was open.
                let position = a.cfg.borrow().queue.iter().position(|v| *v == k);
                if let Some(i) = position {
                    a.change(|c| c.queue[..=i].rotate_right(1));
                }
                win.close()
            });
        }
        let a = self.clone();
        let save = action(&w, &row, "Apply", move |w, b| {
            let selection = files
                .get()
                .map(|list| (list.selected(), list.lengths.len()));
            if selection.as_ref().is_some_and(|(ids, _)| ids.is_empty()) {
                error(w, "Select at least one file");
                return;
            }
            let app = a.clone();
            let key = key.clone();
            let text = tag.text().trim().to_owned();
            let s = a.session.for_task();
            let job = h.clone();
            submit(
                w,
                b,
                Operation::Commit,
                async move {
                    if let Some((ids, count)) = selection
                        && file_selection_changed(job.only_files(), &ids, count)
                    {
                        s.update_only_files(&job, &ids.into_iter().collect())
                            .await?
                    }
                    Ok(())
                },
                move |_| {
                    app.change(|c| {
                        if text.is_empty() {
                            c.tags.remove(&key);
                        } else {
                            c.tags.insert(key, text);
                        }
                    });
                    app.refresh(true)
                },
            );
        });
        flex(&save);
        w.present();
    }
    fn public_tracker_control(
        self: &Ui,
        window: &Window,
        page: &Panel,
        job: &Job,
    ) -> Option<impl Fn() + Clone + use<>> {
        if !can_add_public_tracker(job) {
            return None;
        }
        let row = panel(false, 8);
        row.add_css_class("adaptive");
        let status = label("", "dim");
        status.set_wrap(true);
        flex(&status);
        row.append(&status);
        let toggle = Button::new();
        toggle.set_tooltip_text(Some(PUBLIC_TRACKER));
        row.append(&toggle);
        page.append(&row);
        let update = {
            let job = job.clone();
            let weak = toggle.downgrade();
            move || {
                let Some(toggle) = weak.upgrade() else { return };
                let (title, text) = match job.extra_tracker_peers() {
                    Some(n) => {
                        let text = if job.live().is_some() {
                            let unit = if n == 1 { "address" } else { "addresses" };
                            format!("OpenTrackr · {n} new peer {unit} this session")
                        } else {
                            "OpenTrackr will start when the transfer resumes.".into()
                        };
                        ("Stop using OpenTrackr", text)
                    }
                    None => (
                        "Use OpenTrackr…",
                        "Find more peers for this transfer using a public tracker.".into(),
                    ),
                };
                if toggle.label().as_deref() != Some(title) {
                    toggle.set_label(title);
                }
                if status.label() != text {
                    status.set_label(&text);
                }
            }
        };
        update();
        let app = self.clone();
        let job = job.clone();
        let weak = window.downgrade();
        let refresh = update.clone();
        toggle.connect_clicked(move |button| {
            let Some(win) = weak.upgrade() else { return };
            let enabled = job.extra_tracker_peers().is_none();
            let job = job.clone();
            let app = app.clone();
            let refresh = refresh.clone();
            let button = button.clone();
            button.set_sensitive(false);
            glib::spawn_future_local(async move {
                let confirmed = !enabled
                    || discovery::tracker_consent().choose_future(Some(&win)).await == Ok(1);
                button.set_sensitive(true);
                if !confirmed
                    || !win.is_visible()
                    || !app
                        .session
                        .get(job.id().into())
                        .is_some_and(|h| Arc::ptr_eq(&h, &job))
                {
                    return;
                }
                let key = job.info_hash().as_string();
                if let Err(e) = use_public_tracker(&job, enabled) {
                    error(&win, e);
                    return;
                }
                if !app.change(|cfg| {
                    if enabled {
                        cfg.opentrackr.insert(key);
                    } else {
                        cfg.opentrackr.remove(&key);
                    }
                }) && enabled
                {
                    let _ = use_public_tracker(&job, false);
                }
                refresh();
            });
        });
        Some(update)
    }

    pub fn preferences(self: &Ui) {
        use crate::preferences::{Form, interfaces, note};
        let (w, root) = dialog(self, "Settings", 600);
        root.add_css_class("settings");
        w.set_default_height(620.min(self.win.height()));
        let stack = pages(&root, &["Transfers", "Network", "Schedule"]);
        let transfers = page(&stack, "Transfers");
        let network = page(&stack, "Network");
        network.add_css_class("network");
        let schedule = page(&stack, "Schedule");
        let form = Form::new(&w);
        let cfg = self.cfg.borrow();
        let folders = form_group(&transfers);
        let folder = form.directory(
            &folders,
            "Download folder",
            &cfg.folder.display().to_string(),
        );
        let watch = form.directory(&folders, "Watch folder", &cfg.watch);
        note(
            &transfers,
            "New torrent files in the watch folder are added automatically. Clear the path to turn this off.",
        );
        let limits = form_group(&transfers);
        let slots = form.number(&limits, "Concurrent downloads", cfg.slots as u32, 10000);
        let down = form.number(&limits, "Download limit (KiB/s)", cfg.down, 4000000);
        let up = form.number(&limits, "Upload limit (KiB/s)", cfg.up, 4000000);
        note(
            &transfers,
            "0 means unlimited. The minimum nonzero speed is 16 KiB/s.",
        );

        let connection = form_group(&network);
        let devices = interfaces(&cfg.interface);
        let index = devices
            .iter()
            .position(|name| name == &cfg.interface)
            .unwrap_or_default();
        let interface = form.choice(&connection, "Network interface", &devices, index as u32);
        let port = form.number(&connection, "Incoming port", cfg.port.into(), 65535);
        let peers = form.number(&connection, "Peer limit", cfg.peers as u32, 100000);
        if let Some(addr) = self.session.listen_addr() {
            let incoming = label("", "dim");
            incoming.set_wrap(true);
            connection.append(&incoming);
            let session = self.session.for_task();
            let weak = incoming.downgrade();
            let refresh = move || {
                let Some(label) = weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                if label.is_mapped() {
                    let c = session.stats_snapshot().counters;
                    let text = format!(
                        "Port {} · Incoming handshakes this session · {} TCP, {} µTP",
                        addr.port(),
                        c.incoming_tcp,
                        c.incoming_utp
                    );
                    if label.label() != text {
                        label.set_label(&text);
                    }
                }
                glib::ControlFlow::Continue
            };
            let show = refresh.clone();
            incoming.connect_map(move |_| {
                let _ = show();
            });
            glib::timeout_add_seconds_local(1, refresh);
        }
        peers.set_range(1., 100000.);
        let protocols = form_group(&network);
        let dht = form.switch(
            &protocols,
            "Find peers via DHT",
            "Discover peers without a tracker.",
            cfg.dht,
        );
        let lan = form.switch(
            &protocols,
            "Local peer discovery",
            "Discover other clients on your local network.",
            cfg.lan,
        );
        let upnp = form.switch(
            &protocols,
            "UPnP port forwarding",
            "Ask your router to forward the incoming port.",
            cfg.upnp,
        );
        let utp = form.switch(
            &protocols,
            "Allow µTP connections",
            "Try µTP if TCP fails or takes over 300 ms to connect.",
            cfg.utp,
        );
        note(
            &network,
            "Port 0 picks a port automatically. Restart Flow to apply network changes.",
        );

        let timing = form_group(&schedule);
        let enabled = form.switch(
            &timing,
            "Use alternate speeds daily",
            "Limit transfers during a daily time range.",
            cfg.scheduled,
        );
        timing.append(&gtk::Separator::new(Horizontal));
        let hours = (0..24).map(|h| format!("{h:02}:00")).collect::<Vec<_>>();
        let start = form.choice(&timing, "Start time", &hours, cfg.start.min(23).into());
        let end = form.choice(&timing, "End time", &hours, cfg.end.min(23).into());
        let alternate = form_group(&schedule);
        let alt_down = form.number(&alternate, "Download limit (KiB/s)", cfg.alt_down, 4000000);
        let alt_up = form.number(&alternate, "Upload limit (KiB/s)", cfg.alt_up, 4000000);
        for control in [
            start.upcast_ref::<gtk::Widget>(),
            end.upcast_ref(),
            alt_down.upcast_ref(),
            alt_up.upcast_ref(),
        ] {
            enabled
                .bind_property("active", control, "sensitive")
                .sync_create()
                .build();
        }
        note(
            &schedule,
            "Times follow your local clock. For an overnight schedule, set the end time earlier than the start.",
        );
        root.append(&gtk::Separator::new(Horizontal));
        let footer = panel(false, 8);
        footer.set_homogeneous(true);
        root.append(&footer);
        let weak = w.downgrade();
        footer.append(&button("Cancel", move || {
            if let Some(w) = weak.upgrade() {
                w.close()
            }
        }));
        let initial = footer.first_child().unwrap();
        let a = self.clone();
        action(&w, &footer, "Save settings", move |w, _| {
            let watch = watch.text().trim().to_string();
            if !watch.is_empty()
                && (!std::path::Path::new(&watch).is_absolute()
                    || !std::path::Path::new(&watch).is_dir())
            {
                error(w, "Choose an existing folder to watch");
                return;
            }
            if enabled.is_active() && start.selected() == end.selected() {
                error(w, "Choose different hours for the start and end");
                return;
            }
            let path = PathBuf::from(folder.text().as_str());
            if !path.is_absolute() {
                error(w, "Choose an absolute directory");
                return;
            }
            let rate = |spin: &gtk::SpinButton| match spin.value_as_int() {
                1..=15 => 16,
                n => n as u32,
            };
            if a.change(|c| {
                c.watch = watch;
                c.scheduled = enabled.is_active();
                c.start = start.selected() as u8;
                c.end = end.selected() as u8;
                c.alt_down = rate(&alt_down);
                c.alt_up = rate(&alt_up);
                c.folder = path;
                c.down = rate(&down);
                c.up = rate(&up);
                c.port = port.value_as_int() as u16;
                c.peers = peers.value_as_int() as usize;
                c.dht = dht.is_active();
                c.lan = lan.is_active();
                c.utp = utp.is_active();
                c.upnp = upnp.is_active();
                c.interface = if interface.selected() == 0 {
                    String::new()
                } else {
                    devices[interface.selected() as usize].clone()
                };
                c.slots = slots.value_as_int() as usize
            }) {
                a.apply_limits();
                a.monitor();
                a.refresh(false);
                a.notify("Settings saved");
                w.close()
            }
        });
        gtk::prelude::GtkWindowExt::set_focus(&w, Some(&initial));
        w.present();
    }
    pub fn creator(self: &Ui) {
        let (w, p) = dialog(self, "Create torrent", 605);
        let heading = label("Source", "dim");
        p.append(&heading);
        let line = input_row(&w, &p);
        let source = input(&line, "", "");
        heading.set_mnemonic_widget(Some(&source));
        source.set_placeholder_text(Some("File or folder"));
        let pickers = panel(false, 6);
        pickers.set_homogeneous(true);
        line.append(&pickers);
        browse(&w, &pickers, &source, false);
        browse(&w, &pickers, &source, true);
        let out = input(&p, "Save torrent as", "");
        let o = out.clone();
        let previous = RefCell::new(String::new());
        source.connect_changed(move |e| {
            let text = e.text();
            let suggestion = if text.trim().is_empty() {
                String::new()
            } else {
                format!("{}.torrent", text.trim_end_matches('/'))
            };
            if o.text().is_empty() || o.text().as_str() == previous.borrow().as_str() {
                o.set_text(&suggestion);
            }
            previous.replace(suggestion);
        });
        let trackers = input(&p, "Trackers (space separated, optional)", "");
        let a = self.clone();
        let fields = [source.clone(), out.clone()];
        let create_button = action(&w, &p, "Create torrent", move |w, b| {
            let a = a.clone();
            let path = out.text().to_string();
            a.session.require_grace();
            submit(
                w,
                b,
                Operation::Commit,
                create(
                    source.text().as_str().into(),
                    path.clone().into(),
                    trackers
                        .text()
                        .split_whitespace()
                        .map(str::to_owned)
                        .collect(),
                ),
                move |_| {
                    gtk::AlertDialog::builder()
                        .message("Torrent created")
                        .detail(path)
                        .build()
                        .show(Some(&a.win))
                },
            );
        });
        create_button.set_sensitive(false);
        for field in &fields {
            let button = create_button.downgrade();
            let entries = fields.each_ref().map(|field| field.downgrade());
            field.connect_changed(move |_| {
                if let Some(button) = button.upgrade() {
                    button.set_sensitive(
                        entries.iter().all(|field| {
                            field.upgrade().is_some_and(|e| !e.text().trim().is_empty())
                        }),
                    );
                }
            });
        }
        gtk::prelude::GtkWindowExt::set_focus(&w, Some(&fields[0]));
        w.present();
    }
}

#[cfg(test)]
mod tests {
    use super::file_selection_changed;

    #[test]
    fn file_selection_compares_membership() {
        let selected = &[0, 2, 3];
        assert!(!file_selection_changed(Some(vec![3, 0, 2]), selected, 4));
        assert!(!file_selection_changed(Some(vec![0, 2, 3]), selected, 4));
        assert!(file_selection_changed(Some(vec![3, 1, 0]), selected, 4));
        assert!(file_selection_changed(Some(vec![0, 2]), selected, 4));
        assert!(file_selection_changed(Some(vec![0, 2, 2]), selected, 4));
        assert!(file_selection_changed(Some(vec![0, 2, 4]), selected, 4));
    }

    #[test]
    fn unrestricted_selection_matches_only_all_files() {
        assert!(!file_selection_changed(None, &[0, 1, 2], 3));
        assert!(!file_selection_changed(Some(vec![2, 0, 1]), &[0, 1, 2], 3));
        assert!(file_selection_changed(None, &[0, 2], 3));
        assert!(file_selection_changed(None, &[0, 1, 1], 3));
        assert!(file_selection_changed(None, &[0, 1, 3], 3));
    }
}
