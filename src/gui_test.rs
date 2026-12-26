use super::*;
use librqbit::{ListenerOptions, SessionOptions};
use std::fs;
mod menus;

#[test]
#[ignore = "Run under Xvfb with a private XDG_DATA_HOME"]
fn dashboard() -> Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()?;
    let _enter = rt.enter();
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    STORE.set(root.join("settings")).unwrap();
    let session = |sub: &str| {
        Session::new_with_opts(
            root.join(sub),
            SessionOptions {
                dht: None,
                disable_local_service_discovery: true,
                disable_trackers: true,
                listen: Some(ListenerOptions {
                    listen_addr: "127.0.0.1:0".parse().unwrap(),
                    ipv4_only: true,
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
    };
    let peer = rt.block_on(session("peer"))?;
    let s = rt.block_on(session("client"))?;
    s.ratelimits
        .set_upload_bps(std::num::NonZeroU32::new(3 * 1024 * 1024));
    let mut cfg = Config {
        folder: root.join("client"),
        dht: false,
        lan: false,
        ..Default::default()
    };
    fs::create_dir(root.join("peer"))?;
    fs::create_dir(&cfg.folder)?;
    rt.block_on(async {
        for (i, (name, len, tag)) in [
            ("Ocean currents • North Atlantic", 120, "Data"),
            ("Studio field notes.pdf", 8, "Books"),
            ("Alpine terrain • Elevation tiles", 192, "Maps"),
            ("Mountain light • RAW collection", 256, "Photography"),
            ("Coastal field recordings", 160, "Audio"),
        ]
        .into_iter()
        .enumerate()
        {
            let reverse = i == 0;
            let (from, to, src, dst) = if reverse {
                (&s, &peer, "client", "peer")
            } else {
                (&peer, &s, "peer", "client")
            };
            let path = root.join(src).join(name);
            fs::File::create(&path)?.set_len(len * 1024 * 1024)?;
            let meta = root.join(format!("{i}.torrent"));
            create(path, meta.clone(), vec![]).await?;
            let mut r = inspect(s.clone(), meta.display().to_string()).await?;
            cfg.tags.insert(r.info_hash.as_string(), tag.into());
            let seed = add(
                from.clone(),
                Arc::new(r),
                root.join(src),
                vec![0],
                false,
                true,
            )
            .await?;
            seed.wait_until_initialized().await?;
            r = inspect(s.clone(), meta.display().to_string()).await?;
            r.seen_peers.push(from.listen_addr().unwrap());
            let h = add(
                to.clone(),
                Arc::new(r),
                root.join(dst),
                vec![0],
                i == 2,
                false,
            )
            .await?;
            h.wait_until_initialized().await?;
            if i == 1 {
                tokio::time::timeout(Duration::from_secs(8), h.wait_until_completed()).await??;
            }
            if i == 1 {
                s.ratelimits
                    .set_download_bps(std::num::NonZeroU32::new(9 * 1024 * 1024));
            }
        }
        Ok::<_, anyhow::Error>(())
    })?;
    let app = gtk::Application::builder()
        .application_id("io.flowtorrent.Test")
        .build();
    app.register(gio::Cancellable::NONE)?;
    let css = gtk::CssProvider::new();
    css.load_from_string(include_str!("style.css"));
    gtk::style_context_add_provider_for_display(
        &gdk::Display::default().unwrap(),
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    let win = gtk::ApplicationWindow::builder()
        .application(&app)
        .title("Flow")
        .default_width(1140)
        .default_height(740)
        .build();
    let a = build(&win, s.clone(), cfg);
    let pump = |ms| {
        let event_loop = glib::MainLoop::new(None, false);
        let done = event_loop.clone();
        glib::timeout_add_local_once(Duration::from_millis(ms), move || done.quit());
        event_loop.run();
    };
    pump(350);
    assert_eq!(a.rows.borrow().len(), 5);
    let before = a.graphs[0].sample_count();
    pump(1000);
    let samples = a.graphs[0].sample_count().saturating_sub(before);
    eprintln!("Download graph recorded {samples} samples in one second");
    assert!(
        samples >= 5,
        "graph should sample independently of the row refresh"
    );
    let alpine = jobs(&s).into_iter().find(|h| h.is_paused()).unwrap();
    let id = alpine.id();
    let key = alpine.info_hash().as_string();
    let alpine_row = a.rows.borrow()[&id].base.clone();
    let visible_count = || {
        a.rows
            .borrow()
            .values()
            .filter(|r| r.base.is_visible())
            .count()
    };
    for query in ["Alpine", "MAPS", &key.to_uppercase()] {
        a.query.set_text(query);
        a.refresh(false);
        assert_eq!(visible_count(), 1);
        assert!(alpine_row.is_visible());
    }
    a.select(id);
    assert!(alpine_row.has_css_class("selected"));
    a.query.set_text("Terrain data");
    a.refresh(false);
    assert_eq!(visible_count(), 0);
    assert_eq!(a.selected.get(), None);
    assert!(!alpine_row.has_css_class("selected"));
    assert_eq!(a.empty_title.label(), "No matching transfers");
    a.empty_action.emit_clicked();
    assert_eq!(a.query.text(), "");
    assert_eq!(a.filter.get(), 0);
    assert_eq!(visible_count(), 5);
    a.query.set_text("Terrain data");
    a.cfg
        .borrow_mut()
        .tags
        .insert(key.clone(), "Terrain data".into());
    a.refresh(false);
    assert_eq!(
        visible_count(),
        1,
        "tag edit should update the current search"
    );
    a.cfg.borrow_mut().tags.insert(key.clone(), "Maps".into());
    a.query.set_text("");
    a.cfg.borrow_mut().queue.push(key);
    a.filter.set(4);
    a.refresh(false);
    assert_eq!(visible_count(), 1);
    assert_eq!(
        a.rows.borrow()[&id].toggle.icon_name().as_deref(),
        Some("media-playback-stop-symbolic")
    );
    a.cfg.borrow_mut().queue.clear();
    a.filter.set(0);
    a.sort.set_selected(1);
    assert!(alpine_row.prev_sibling().is_none());
    assert_eq!(
        a.rows.borrow()[&id].toggle.icon_name().as_deref(),
        Some("media-playback-start-symbolic")
    );
    a.sort.set_selected(2);
    let largest = jobs(&s)
        .into_iter()
        .max_by_key(|h| h.stats().total_bytes)
        .unwrap();
    assert!(a.rows.borrow()[&largest.id()].base.prev_sibling().is_none());
    a.sort.set_selected(0);
    assert_eq!(visible_count(), 5);
    let plain = gdk::ModifierType::empty();
    a.query.grab_focus();
    a.query.set_text("Alpine");
    for key in [gdk::Key::space, gdk::Key::Delete, gdk::Key::Return] {
        assert_eq!(a.dashboard_key(key, plain), glib::Propagation::Proceed);
    }
    a.query.emit_by_name::<()>("activate", &[]);
    assert_eq!(a.selected.get(), Some(id));
    assert!(alpine_row.has_focus());
    a.query.set_text("");
    a.refresh(false);
    assert_eq!(
        a.dashboard_key(gdk::Key::Home, plain),
        glib::Propagation::Stop
    );
    assert!(a.list.first_child().unwrap().has_focus());
    assert_eq!(
        a.dashboard_key(gdk::Key::End, plain),
        glib::Propagation::Stop
    );
    assert!(a.list.last_child().unwrap().has_focus());
    gtk::prelude::GtkWindowExt::set_focus(&win, gtk::Widget::NONE);
    a.selected.set(None);
    for row in a.rows.borrow().values() {
        row.base.remove_css_class("selected");
    }
    if let Ok(path) = std::env::var("FLOW_CAPTURE") {
        for i in 0..std::env::var("FLOW_SECONDS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(21u32)
        {
            s.ratelimits
                .set_download_bps(std::num::NonZeroU32::new((2 + i % 5) * 1024 * 1024));
            pump(1000);
        }
        let status = std::process::Command::new("import")
            .args(["-window", "root", "-crop", "1140x740+0+0", "+repage", &path])
            .status()?;
        assert!(status.success());
    }
    for (width, height, name) in [
        (280, 350, "tiny"),
        (820, 640, "tablet"),
        (410, 810, "narrow"),
        (330, 440, "small"),
        (520, 510, "medium"),
        (640, 480, "compact"),
        (905, 590, "mid"),
        (1050, 390, "short"),
        (1140, 740, "wide"),
    ] {
        win.set_default_size(width, height);
        pump(380);
        assert!(
            win.width() <= width && win.height() <= height,
            "window could not shrink to {name}"
        );
        let shell = win.child().unwrap().downcast::<gtk::Overlay>().unwrap();
        let scroll = shell
            .child()
            .unwrap()
            .downcast::<gtk::ScrolledWindow>()
            .unwrap();
        let adj = scroll.hadjustment();
        assert!(
            adj.upper() <= adj.page_size() + 1.,
            "horizontal overflow at {name}"
        );
        eprintln!(
            "{name} allocation {}x{} outer {}x{}",
            win.width(),
            win.height(),
            a.list.width(),
            a.list.height()
        );
        if let Ok(folder) = std::env::var("FLOW_SIZES") {
            let status = std::process::Command::new("import")
                .args([
                    "-window",
                    "root",
                    "-crop",
                    &format!("{width}x{height}+0+0"),
                    "+repage",
                    &format!("{folder}/{name}.png"),
                ])
                .status()?;
            assert!(status.success());
        }
    }
    let capture = |name: &str, width: i32, height: i32| {
        if let Ok(folder) = std::env::var("FLOW_SIZES") {
            let _ = std::process::Command::new("import")
                .args([
                    "-window",
                    "root",
                    "-crop",
                    &format!("{width}x{height}+0+0"),
                    "+repage",
                    &format!("{folder}/{name}.png"),
                ])
                .status()
                .unwrap();
        }
    };
    let menu = a
        .rows
        .borrow()
        .values()
        .find(|r| r.base.prev_sibling().is_none())
        .unwrap()
        .actions
        .last_child()
        .unwrap()
        .downcast::<gtk::MenuButton>()
        .unwrap();
    assert!(menu.popover().is_none());
    menu.popup();
    pump(350);
    assert!(menu.popover().is_some_and(|p| p.is_visible()));
    capture("actions", 1140, 740);
    menu.popdown();
    pump(250);
    menus::check(&a, &alpine, &pump);
    a.preferences();
    pump(400);
    let dialog = gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|obj| obj.downcast::<Window>().ok())
        .find(|window| window.is_visible() && window.is_modal())
        .unwrap();
    fn descendants(root: &gtk::Widget) -> Vec<gtk::Widget> {
        let mut result = vec![];
        let mut next = root.first_child();
        while let Some(w) = next {
            next = w.next_sibling();
            result.extend(descendants(&w));
            result.push(w);
        }
        result
    }
    let settings = descendants(dialog.upcast_ref())
        .into_iter()
        .find_map(|widget| {
            widget
                .downcast::<gtk::Stack>()
                .ok()
                .filter(|s| s.child_by_name("Network").is_some())
        })
        .unwrap();
    for narrow in [false, true] {
        if narrow {
            dialog.set_default_size(360, 650);
            pump(300)
        }
        let mut bounds = None;
        for (page, name) in [
            ("Transfers", "settings"),
            ("Network", "network"),
            ("Schedule", "schedule"),
        ] {
            let tab = descendants(dialog.upcast_ref())
                .into_iter()
                .filter_map(|obj| obj.downcast::<gtk::ToggleButton>().ok())
                .find(|b| b.tooltip_text().as_deref() == Some(page))
                .unwrap();
            tab.emit_clicked();
            assert_eq!(settings.visible_child_name().as_deref(), Some(page));
            if page == "Schedule" {
                let toggle = descendants(&settings.visible_child().unwrap())
                    .into_iter()
                    .find_map(|w| w.downcast::<gtk::Switch>().ok())
                    .unwrap();
                toggle.set_active(true);
            }
            if page == "Network" {
                let port = s.listen_addr().unwrap().port().to_string();
                assert!(
                    descendants(&settings.visible_child().unwrap())
                        .iter()
                        .filter_map(|w| w.downcast_ref::<Label>())
                        .any(|l| l.text().contains(&port) && l.text().contains("TCP"))
                );
            }
            pump(400);
            let name = if narrow {
                format!("{name}-narrow")
            } else {
                name.into()
            };
            capture(&name, dialog.width() + 10, dialog.height() + 10);
            let widgets = descendants(dialog.upcast_ref());
            let save = widgets
                .iter()
                .find(|w| w.has_css_class("accent"))
                .unwrap()
                .compute_bounds(&dialog)
                .unwrap();
            assert!(
                save.y() + save.height() <= dialog.height() as f32,
                "hidden Save action on {name}"
            );
            let tabs = widgets
                .iter()
                .find(|w| w.has_css_class("segments"))
                .unwrap();
            for label in descendants(tabs)
                .iter()
                .filter_map(|w| w.downcast_ref::<Label>())
            {
                assert!(
                    !label.layout().is_ellipsized(),
                    "truncated {} tab",
                    label.text()
                );
            }
            for w in descendants(&settings.visible_child().unwrap())
                .iter()
                .filter(|w| w.has_css_class("editor"))
            {
                let b = w.compute_bounds(&dialog).unwrap();
                let measured = (
                    b.x().round() as i32,
                    b.width().round() as i32,
                    b.height().round() as i32,
                );
                eprintln!("{name} editor {measured:?}");
                if let Some(first) = bounds {
                    assert_eq!(measured, first, "editor alignment on {name}");
                }
                bounds = Some(measured);
            }
        }
    }
    dialog.close();
    pump(250);
    for kind in ["details", "review"] {
        if kind == "details" {
            a.details(
                jobs(&s)
                    .into_iter()
                    .find(|h| h.name().unwrap_or_default().starts_with("Coastal"))
                    .unwrap(),
            );
        } else {
            a.add_dialog(root.join("4.torrent").display().to_string())
        }
        pump(500);
        let popup = gtk::Window::list_toplevels()
            .into_iter()
            .filter_map(|obj| obj.downcast::<Window>().ok())
            .find(|window| window.is_visible() && window.is_modal())
            .unwrap();
        capture(kind, popup.width() + 10, popup.height() + 10);
        let widgets = || descendants(popup.upcast_ref());
        let tab = |name| {
            widgets()
                .into_iter()
                .filter_map(|obj| obj.downcast::<gtk::ToggleButton>().ok())
                .find(|b| b.tooltip_text().as_deref() == Some(name))
                .unwrap()
                .emit_clicked();
            pump(250);
        };
        if kind == "details" {
            assert!(!widgets().iter().any(|w| w.has_css_class("filebox")));
            tab("Files");
            capture("files", popup.width() + 10, popup.height() + 10);
        }
        let filebox = widgets()
            .into_iter()
            .find(|w| w.has_css_class("filebox"))
            .unwrap();
        let file = descendants(&filebox)
            .into_iter()
            .find_map(|obj| obj.downcast::<gtk::CheckButton>().ok())
            .unwrap();
        assert!(file.is_active());
        for (text, selected) in [("None", false), ("All", true)] {
            let buttons: Vec<_> = widgets()
                .into_iter()
                .filter_map(|obj| obj.downcast::<Button>().ok())
                .collect();
            buttons
                .iter()
                .find(|b| b.label().as_deref() == Some(text))
                .unwrap()
                .emit_clicked();
            assert_eq!(file.is_active(), selected);
            if kind == "review" {
                let add = buttons
                    .iter()
                    .find(|b| b.label().is_some_and(|l| l.starts_with("Add transfer")))
                    .unwrap();
                assert_eq!(add.is_sensitive(), selected);
            }
        }
        if kind == "details" {
            tab("Peers");
            pump(1250);
            capture("peers", popup.width() + 10, popup.height() + 10);
            assert!(
                widgets()
                    .iter()
                    .filter_map(|w| w.downcast_ref::<Label>())
                    .any(|l| l.is_mapped() && l.is_selectable() && !l.text().is_empty())
            );
            tab("Trackers");
            capture("trackers", popup.width() + 10, popup.height() + 10);
            assert!(
                widgets()
                    .iter()
                    .filter_map(|w| w.downcast_ref::<Button>())
                    .any(|b| b.is_mapped() && b.label().as_deref() == Some("Use OpenTrackr…"))
            );
            assert!(a.cfg.borrow().opentrackr.is_empty());
        }
        popup.close();
        pump(250);
    }
    win.set_default_size(365, 525);
    pump(200);
    for kind in ["details", "preferences", "create", "add"] {
        match kind {
            "details" => a.details(jobs(&s)[0].clone()),
            "preferences" => a.preferences(),
            "create" => a.creator(),
            _ => a.add_dialog(String::new()),
        }
        pump(200);
        let popup = gtk::Window::list_toplevels()
            .into_iter()
            .filter_map(|obj| obj.downcast::<Window>().ok())
            .find(|window| window.is_visible() && window.is_modal())
            .expect("visible dialog");
        let shell = popup.child().unwrap().downcast::<gtk::Overlay>().unwrap();
        let scroll = shell
            .child()
            .unwrap()
            .downcast::<gtk::ScrolledWindow>()
            .unwrap();
        let adj = scroll.hadjustment();
        capture(
            &format!("{kind}-compact"),
            popup.width() + 10,
            popup.height() + 10,
        );
        let assert_action_visible = || {
            let action = popup.default_widget().expect("primary action");
            let bounds = action.compute_bounds(&scroll).unwrap();
            assert!(
                action.is_mapped()
                    && bounds.y() >= 0.
                    && bounds.y() + bounds.height() <= scroll.height() as f32,
                "primary action clipped in {kind}"
            );
        };
        if matches!(kind, "add" | "create") {
            assert_action_visible();
        }
        if kind == "add" {
            let entry = descendants(popup.upcast_ref())
                .into_iter()
                .find_map(|widget| widget.downcast::<gtk::Entry>().ok())
                .unwrap();
            entry.set_text(&"a".repeat(40));
            pump(250);
            assert_action_visible();
            capture("add-magnet", popup.width() + 10, popup.height() + 10);
        }
        if kind == "create" {
            let widgets = descendants(popup.upcast_ref());
            let entries: Vec<_> = widgets
                .iter()
                .filter_map(|w| w.downcast_ref::<gtk::Entry>())
                .collect();
            let create = widgets
                .iter()
                .filter_map(|w| w.downcast_ref::<Button>())
                .find(|b| b.label().as_deref() == Some("Create torrent"))
                .unwrap();
            assert!(!create.is_sensitive());
            entries[0].set_text("/tmp/source/");
            assert_eq!(entries[1].text(), "/tmp/source.torrent");
            assert!(create.is_sensitive());
            entries[1].set_text("/tmp/custom.torrent");
            entries[0].set_text("/tmp/other");
            assert_eq!(entries[1].text(), "/tmp/custom.torrent");
        }
        eprintln!(
            "{kind} {}x{} overflow {}",
            popup.width(),
            popup.height(),
            adj.upper() - adj.page_size()
        );
        assert!(
            adj.upper() <= adj.page_size() + 1.,
            "horizontal overflow in {kind}"
        );
        popup.close();
        pump(100);
    }
    let job = jobs(&s).into_iter().find(|h| h.is_paused()).unwrap();
    let toggle = a.rows.borrow().get(&job.id()).unwrap().toggle.clone();
    toggle.emit_clicked();
    pump(450);
    assert!(!job.is_paused());
    toggle.emit_clicked();
    pump(450);
    assert!(job.is_paused());
    let watch = root.join("inbox");
    fs::create_dir(&watch)?;
    a.cfg.borrow_mut().watch = watch.display().to_string();
    a.monitor();
    let source = root.join("Watched file");
    fs::write(&source, b"Flow test")?;
    let out = root.join("watched.torrent");
    rt.block_on(create(source, out.clone(), vec![]))?;
    fs::rename(out, watch.join("watched.torrent"))?;
    pump(1800);
    assert_eq!(jobs(&s).len(), 6, "watched file");
    assert!(a.cfg.borrow().queue.is_empty());
    win.set_default_size(1100, 720);
    pump(350);
    let sample = root.join("peer").join("Local magnet test");
    fs::write(&sample, b"Metadata discovery")?;
    let meta = root.join("lookup.torrent");
    rt.block_on(create(sample, meta.clone(), vec![]))?;
    let r = rt.block_on(inspect(peer.clone(), meta.display().to_string()))?;
    let seed = rt.block_on(add(
        peer.clone(),
        Arc::new(r),
        root.join("peer"),
        vec![0],
        false,
        true,
    ))?;
    rt.block_on(seed.wait_until_initialized())?;
    let bare = magnet(&seed);
    win.set_default_size(420, 610);
    pump(250);
    a.lookup(bare.clone(), false)?;
    pump(300);
    capture("lookup-narrow", 420, 610);
    let shell = win.child().unwrap().downcast::<gtk::Overlay>().unwrap();
    let scroll = shell
        .child()
        .unwrap()
        .downcast::<gtk::ScrolledWindow>()
        .unwrap();
    let adj = scroll.hadjustment();
    assert!(
        adj.upper() <= adj.page_size() + 1.,
        "failed lookup overflows narrow window"
    );
    let action = || {
        a.lookups
            .first_child()
            .unwrap()
            .last_child()
            .unwrap()
            .first_child()
            .unwrap()
            .downcast::<Button>()
            .unwrap()
    };
    assert_eq!(action().label().as_deref(), Some("Retry"));
    a.lookups
        .first_child()
        .unwrap()
        .last_child()
        .unwrap()
        .last_child()
        .unwrap()
        .downcast::<Button>()
        .unwrap()
        .emit_clicked();
    assert!(a.pending.borrow().is_empty());
    win.set_default_size(1100, 720);
    pump(250);
    let link = format!("{}&x.pe={}", bare, peer.listen_addr().unwrap());
    a.lookup(link.clone(), true)?;
    a.lookup(link.clone(), true)?;
    assert_eq!(a.pending.borrow().len(), 1);
    pump(950);
    assert!(a.pending.borrow().is_empty());
    let review = gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|obj| obj.downcast::<Window>().ok())
        .find(|window| window.is_visible() && window.is_modal())
        .unwrap();
    assert_eq!(review.title().as_deref(), Some("Review transfer"));
    review.close();
    pump(100);
    let output = root.join("client").join("Local magnet test");
    fs::write(&output, b"Existing data")?;
    WidgetExt::clipboard(&win).set_text(&format!("  {link}  "));
    a.paste_transfer();
    for _ in 0..50 {
        pump(100);
        if a.lookups.first_child().is_some() && action().label().as_deref() == Some("Review files")
        {
            break;
        }
    }
    assert_eq!(action().label().as_deref(), Some("Review files"));
    assert_eq!(fs::read(&output)?, b"Existing data");
    a.lookups
        .first_child()
        .unwrap()
        .last_child()
        .unwrap()
        .last_child()
        .unwrap()
        .downcast::<Button>()
        .unwrap()
        .emit_clicked();
    assert!(a.pending.borrow().is_empty());
    fs::remove_file(&output)?;
    a.paste_transfer();
    for _ in 0..80 {
        pump(100);
        if fs::read(&output).is_ok_and(|bytes| bytes == b"Metadata discovery") {
            break;
        }
    }
    assert!(a.pending.borrow().is_empty());
    assert_eq!(fs::read(output)?, b"Metadata discovery");
    assert_eq!(
        jobs(&s)
            .iter()
            .filter(|j| j.info_hash() == seed.info_hash())
            .count(),
        1
    );
    assert!(a.cfg.borrow().queue.is_empty());
    assert!(
        !gtk::Window::list_toplevels()
            .into_iter()
            .filter_map(|obj| obj.downcast::<Window>().ok())
            .any(|w| w.is_visible() && w.is_modal())
    );
    a.refresh(false);
    pump(1500);
    capture("magnet-ready", 1100, 720);

    // Keep these transfers unfinished and disconnected to make slot use
    // deterministic. A manually paused transfer must never be auto-started.
    for h in jobs(&s) {
        if h.live().is_some() && !h.stats().finished {
            rt.block_on(s.pause(&h))?;
        }
    }
    let mut batch = Vec::new();
    for i in 0..5 {
        let path = root.join(format!("Queue test {i}"));
        fs::write(&path, [i])?;
        let meta = path.with_extension("torrent");
        rt.block_on(create(path, meta.clone(), vec![]))?;
        let r = rt.block_on(inspect(s.clone(), meta.display().to_string()))?;
        let h = rt.block_on(add(
            s.clone(),
            Arc::new(r),
            root.join("client"),
            vec![0],
            true,
            false,
        ))?;
        rt.block_on(h.wait_until_initialized())?;
        batch.push(h);
    }
    a.change(|cfg| {
        cfg.slots = 1;
        cfg.queue = batch.iter().map(|h| h.info_hash().as_string()).collect();
    });
    a.refresh(true);
    pump(200);
    assert!(batch[0].live().is_some());
    assert!(batch[1..].iter().all(|h| h.is_paused()));
    a.toggle(batch[0].clone());
    pump(200);
    assert!(batch[0].is_paused());
    assert!(batch[1].live().is_some());
    assert!(batch[2..].iter().all(|h| h.is_paused()));

    // One refresh should fill every free slot, even between one-second ticks.
    a.change(|cfg| cfg.slots = 0);
    a.refresh(true);
    pump(450);
    assert!(batch[1..].iter().all(|h| h.live().is_some()));
    assert!(batch[0].is_paused() && alpine.is_paused());
    assert!(a.cfg.borrow().queue.is_empty());
    assert!(Config::load()?.queue.is_empty());
    win.close();
    Ok(())
}

// Time the synchronous work GTK has to finish before it can draw another frame.
// Keep the session local, paused and deterministic across runs.
#[test]
#[ignore = "Run with make perf-test"]
fn transfer_list_benchmark() -> Result<()> {
    use std::time::Instant;

    let rt = tokio::runtime::Runtime::new()?;
    let _enter = rt.enter();
    let tmp = tempfile::tempdir()?;
    let folder = tmp.path().join("client");
    let mut cfg = Config {
        folder: folder.clone(),
        dht: false,
        lan: false,
        ..Default::default()
    };
    let s = rt.block_on(Session::new_with_opts(
        folder.clone(),
        SessionOptions {
            dht: None,
            listen: None,
            disable_local_service_discovery: true,
            disable_trackers: true,
            ..Default::default()
        },
    ))?;
    const COUNT: usize = 250;
    rt.block_on(async {
        for i in 0..COUNT {
            let path = tmp.path().join(format!("Sample {i:03}"));
            fs::write(&path, i.to_le_bytes())?;
            let meta = path.with_extension("torrent");
            create(path, meta.clone(), vec![]).await?;
            let r = inspect(s.clone(), meta.display().to_string()).await?;
            cfg.queue.push(r.info_hash.as_string());
            let h = add(s.clone(), Arc::new(r), folder.clone(), vec![0], true, false).await?;
            h.wait_until_initialized().await?;
        }
        Ok::<_, anyhow::Error>(())
    })?;
    let app = gtk::Application::builder()
        .application_id("io.flowtorrent.Benchmark")
        .build();
    app.register(gio::Cancellable::NONE)?;
    let win = gtk::ApplicationWindow::builder()
        .application(&app)
        .default_width(1140)
        .default_height(740)
        .build();
    let start = Instant::now();
    let a = build(&win, s, cfg);
    eprintln!(
        "{COUNT} queued transfers, build and present: {:?}",
        start.elapsed()
    );
    assert_eq!(a.rows.borrow().len(), COUNT);
    for (query, expected) in [("", COUNT), ("sample 12", 10), ("no matches", 0)] {
        a.query.set_text(query);
        a.refresh(false);
        assert_eq!(
            a.rows
                .borrow()
                .values()
                .filter(|r| r.base.is_visible())
                .count(),
            expected
        );
        let mut times = Vec::new();
        for _ in 0..101 {
            let start = Instant::now();
            a.refresh(false);
            times.push(start.elapsed());
        }
        times.sort_unstable();
        eprintln!(
            "refresh {query:?} median {:?}, p95 {:?}",
            times[50], times[95]
        );
    }
    win.close();
    Ok(())
}
