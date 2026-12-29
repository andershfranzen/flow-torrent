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
    pad(&p, 20);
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
        let inset = if width < 480 { 12 } else { 20 };
        let slim = width < 440;
        let next = Some((compact, inset, slim));
        if layout.replace(next) == next {
            return;
        }
        pad(&content, inset);
        fn adapt(p: &Panel, compact: bool, slim: bool) {
            if p.has_css_class("page") {
                p.set_spacing(if compact { 7 } else { 12 })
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
                if let Some(l) = child.downcast_ref::<Label>() {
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
    keys.connect_key_pressed(move |_, k, _, _| {
        if k == gdk::Key::Escape
            && let Some(w) = weak.upgrade()
            && w.is_deletable()
        {
            w.close();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    w.add_controller(keys);
    w.connect_close_request(|w| {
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
fn input(p: &Panel, title: &str, text: &str) -> Entry {
    if !title.is_empty() {
        p.append(&label(title, "dim"))
    }
    let e = Entry::new();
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
}

impl FileList {
    fn new(
        p: &Panel,
        lengths: Vec<u64>,
        only: Option<&[usize]>,
        name: impl Fn(usize) -> String + 'static,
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
        let title = label(&format!("{count} {unit}"), "dim");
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

        let files = Self { selection, lengths };
        let sc = scroll(&files.view());
        sc.add_css_class("filebox");
        sc.set_min_content_height(145);
        p.append(&sc);
        files
    }

    // ListView recycles rows. Keep selection in the model, including off-screen files.
    fn view(&self) -> gtk::ListView {
        let factory = gtk::SignalListItemFactory::new();
        let model = self.selection.clone();
        let sizes = self.lengths.clone();
        factory.connect_setup(move |_, obj| {
            let item = obj.downcast_ref::<gtk::ListItem>().unwrap();
            item.set_selectable(false);
            item.set_activatable(false);
            let line = panel(false, 10);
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
                    bytes.set_label(&size(sizes[item.position() as usize]));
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
        p.append(&label(
            "Magnet link, info hash, torrent URL or local file",
            "dim",
        ));
        let row = panel(false, 8);
        row.add_css_class("adaptive");
        p.append(&row);
        let e = input(&row, "", src.trim());
        browse(&w, &row, &e, false);
        let tracker = input(&p, "Additional tracker (optional)", "");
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
            move |entry: &Entry| {
                let (Some(b), Some(preview)) = (b.upgrade(), preview.upgrade()) else {
                    return;
                };
                let magnet = is_magnet(entry.text().trim());
                extra.set_visible(magnet);
                heading.set_visible(magnet);
                preview.set_visible(magnet);
                b.set_label(if magnet && !preview.is_active() {
                    "Add transfer"
                } else {
                    "Review files"
                });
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
        let submit_button = b.downgrade();
        e.connect_activate(move |_| {
            if let Some(b) = submit_button.upgrade()
                && b.is_sensitive()
            {
                b.emit_clicked()
            }
        });
        w.present();
        if auto && !src.trim().is_empty() {
            b.emit_clicked()
        }
    }
    pub fn review(self: &Ui, r: Arc<librqbit::ListOnlyResponse>) {
        let (w, p) = dialog(self, "Review transfer", 640);
        let name = r.info.name().unwrap_or_default().into_owned();
        let t = label(&name, "title");
        clip(&t);
        p.append(&t);
        let path = default_destination(self.cfg.borrow().folder.clone(), &r);
        p.append(&label("Save files in", "dim"));
        let line = panel(false, 6);
        line.add_css_class("adaptive");
        p.append(&line);
        let dest = input(&line, "", &path.display().to_string());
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
            let cfg = a.cfg.borrow();
            let queue = !paused.is_active()
                && cfg.slots > 0
                && (!cfg.queue.is_empty() || !cfg.has_slot(&a.session));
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
                    a.refresh(false);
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
                            c.queue.retain(|k| k != &key);
                        });
                        app.refresh(false);
                    },
                );
            }
        });
    }
    pub fn details(self: &Ui, h: Job) {
        let (w, p) = dialog(self, "Transfer details", 710);
        w.set_default_height(525.min(self.win.height()));
        let title = label(&h.name().unwrap_or_default(), "title");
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
            let progress = job.stats().file_progress;
            file_list.get_or_init(|| {
                FileList::new(
                    content,
                    meta.file_infos.iter().map(|f| f.len).collect(),
                    job.only_files().as_deref(),
                    move |i| {
                        let f = &meta.file_infos[i];
                        let bytes = progress.get(i).copied().unwrap_or_default();
                        let percent = 100. * bytes as f64 / f.len.max(1) as f64;
                        format!("{percent:3.0}%    {}", f.relative_filename.display())
                    },
                )
            });
        });
        let peers = Rc::new(peers::PeerList::new(&page("Peers")));
        let trackers = page("Trackers");
        let tr = label(
            &h.shared()
                .trackers
                .iter()
                .map(|u| u.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            "",
        );
        tr.set_selectable(true);
        tr.set_wrap(true);
        tr.set_wrap_mode(gtk::pango::WrapMode::Char);
        tr.set_valign(gtk::Align::Start);
        if tr.text().is_empty() {
            tr.set_label("No trackers in this torrent")
        }
        trackers.append(&scroll(&tr));
        let job = h.clone();
        let refresh = move |stack: &gtk::Stack| match stack.visible_child_name().as_deref() {
            Some("Overview") => {
                let st = summary_stats(&job);
                let activity = st.error.unwrap_or_else(|| st.live.map(|live| {
                        let peers = &live.snapshot.peer_stats;
                        format!(
                            "{} received this session  ·  {} connected  ·  {} connecting  ·  {} {}",
                            size(live.snapshot.fetched_bytes), peers.live, peers.connecting, peers.live_seeders,
                            if peers.live_seeders == 1 { "seeder" } else { "seeders" }
                        )
                    }).unwrap_or_default());
                let summary = format!(
                    "{} of {}    ·    {} uploaded    ·    {}\n{}",
                    size(st.progress_bytes),
                    size(st.total_bytes),
                    size(st.uploaded_bytes),
                    st.state,
                    activity
                );
                if status.label() != summary {
                    status.set_label(&summary);
                }
            }
            Some("Peers") => {
                let mut lines = vec![];
                if let Some(live) = job.live() {
                    for (addr, p) in live.per_peer_stats_snapshot(Default::default()).peers {
                        lines.push(format!(
                            "{addr}    {}    ↓ {}    ↑ {}",
                            p.client_name.unwrap_or_default(),
                            size(p.counters.fetched_bytes),
                            size(p.counters.uploaded_bytes)
                        ))
                    }
                }
                peers.update(lines);
            }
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
        row.add_css_class("adaptive");
        p.append(&row);
        let job = h.clone();
        let a = self.clone();
        let win = w.clone();
        let remove = button("Remove", move || {
            win.close();
            a.remove(job.clone())
        });
        remove.add_css_class("danger");
        row.append(&remove);
        let uri = gio::File::for_path(h.output_folder()).uri();
        let win = w.clone();
        row.append(&button("Open folder", move || {
            if let Err(e) = gio::AppInfo::launch_default_for_uri(&uri, gio::AppLaunchContext::NONE)
            {
                error(&win, e)
            }
        }));
        let link = magnet(&h);
        row.append(&button("Copy magnet", move || {
            gdk::Display::default().unwrap().clipboard().set_text(&link)
        }));
        if self.cfg.borrow().queue.contains(&key) {
            let a = self.clone();
            let k = key.clone();
            let win = w.clone();
            row.append(&button("Queue first", move || {
                // The queue may have changed while the dialog was open.
                let position = a.cfg.borrow().queue.iter().position(|v| *v == k);
                if let Some(i) = position {
                    a.change(|c| c.queue[..=i].rotate_right(1));
                }
                win.close()
            }));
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
            let text = tag.text().to_string();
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
                        c.tags.insert(key, text);
                    });
                    app.refresh(false)
                },
            );
        });
        flex(&save);
        w.present();
    }
    pub fn preferences(self: &Ui) {
        use crate::preferences::{Form, interfaces, note};
        let (w, root) = dialog(self, "Settings", 600);
        root.add_css_class("settings");
        w.set_default_height(596.min(self.win.height()));
        let stack = pages(&root, &["Transfers", "Network", "Schedule"]);
        let transfers = page(&stack, "Transfers");
        let network = page(&stack, "Network");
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
            "Try µTP if TCP fails or takes over a second to connect.",
            cfg.utp,
        );
        note(
            &network,
            "Port 0 selects a port automatically. Network changes apply after restarting Flow.",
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
        p.append(&label("Source", "dim"));
        let line = panel(false, 6);
        line.add_css_class("adaptive");
        p.append(&line);
        let source = input(&line, "", "");
        browse(&w, &line, &source, false);
        browse(&w, &line, &source, true);
        let out = input(&p, "Save torrent as", "");
        let o = out.clone();
        source.connect_changed(move |e| o.set_text(&format!("{}.torrent", e.text())));
        let trackers = input(&p, "Trackers (space separated, optional)", "");
        let a = self.clone();
        action(&w, &p, "Create torrent", move |w, b| {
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
