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
    let app = gtk::Application::builder()
        .application_id("io.flowtorrent.Test")
        .build();
    app.register(gio::Cancellable::NONE)?;
    appearance::install();
    let win = gtk::ApplicationWindow::builder()
        .application(&app)
        .title("Flow")
        .default_width(1140)
        .default_height(740)
        .build();
    let a = build(&win, s.clone(), cfg.clone());
    let pump = |ms| {
        let event_loop = glib::MainLoop::new(None, false);
        let done = event_loop.clone();
        glib::timeout_add_local_once(Duration::from_millis(ms), move || done.quit());
        event_loop.run();
    };
    pump(350);
    let capture = |name: &str, width: i32, height: i32| {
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
                .status()
                .unwrap();
            assert!(status.success());
        }
    };
    assert!(a.empty.widget.is_mapped());
    assert_eq!(a.empty.action.label().as_deref(), Some("Open torrent file"));
    assert!(!a.bulk.is_sensitive());
    capture("home", 1140, 740);
    let toolbar_button = |icon: &str| {
        descendants(win.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<Button>().ok())
            .find(|b| b.icon_name().as_deref() == Some(icon))
            .unwrap()
    };
    let add_button = toolbar_button("list-add-symbolic");
    let sidebar_toggle = toolbar_button("sidebar-show-symbolic");
    let status_menu = a
        .filter
        .parent()
        .unwrap()
        .downcast::<gtk::Revealer>()
        .unwrap();
    let previous = descendants(win.upcast_ref())
        .into_iter()
        .find_map(|w| w.downcast::<gtk::Picture>().ok())
        .unwrap();
    assert!(!previous.can_target());
    let check_cards = |stacked: bool| {
        let positions: Vec<_> = a
            .metrics
            .iter()
            .map(|metric| {
                assert!(metric.is_mapped());
                metric.compute_bounds(&win).unwrap().y()
            })
            .collect();
        assert_eq!(positions[0], positions[1]);
        assert_eq!(positions[2], positions[3]);
        assert_eq!(positions[0] < positions[2], stacked);
    };
    let tabs = descendants(win.upcast_ref())
        .into_iter()
        .filter(|w| w.has_css_class("tab"))
        .filter_map(|w| w.downcast::<gtk::ToggleButton>().ok())
        .collect::<Vec<_>>();
    assert_eq!(tabs.len(), FILTERS.len());
    // Both the sidebar and the compact picker should leave the toolbar in place.
    for width in [1140, 820, 365] {
        win.set_default_size(width, 740);
        pump(150);
        assert!(add_button.is_mapped() && add_button.label().is_none());
        check_cards(width == 365);
        assert_eq!(sidebar_toggle.is_mapped(), width == 1140);
        let geometry = || {
            (
                a.query.compute_bounds(&win).unwrap(),
                a.sort.compute_bounds(&win).unwrap(),
                a.filter
                    .is_mapped()
                    .then(|| a.filter.compute_bounds(&win).unwrap()),
            )
        };
        let initial = geometry();
        for (index, tab) in tabs.iter().enumerate() {
            if tab.is_mapped() {
                tab.emit_clicked();
            } else {
                a.filter.set_selected(index as u32);
            }
            pump(75);
            assert!(tab.is_active());
            assert_eq!(
                geometry(),
                initial,
                "toolbar shifted at {width} on {}",
                FILTERS[index].0
            );
        }
        a.filter.set_selected(0);
        for index in [1, 2, 3, 0] {
            a.sort.set_selected(index);
            pump(75);
            assert_eq!(
                geometry(),
                initial,
                "toolbar shifted at {width} on sort {index}"
            );
        }
    }
    win.set_default_size(1140, 740);
    pump(200);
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
    a.cfg.borrow_mut().tags = cfg.tags;
    a.refresh(false);
    pump(350);
    assert_eq!(a.rows.borrow().len(), 5);
    assert!(a.bulk.is_sensitive());
    assert!(!a.filter.is_mapped());
    assert_eq!(a.filter_counts[0].label(), "5");
    assert_eq!(a.filter_counts[2].label(), "1");
    assert!(
        !a.query
            .state_flags()
            .contains(gtk::StateFlags::FOCUS_WITHIN)
    );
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
    tabs[2].emit_clicked();
    assert_eq!(a.filter.selected(), 2);
    assert_eq!(visible_count(), 1);
    assert!(alpine_row.is_visible());
    let expanded_width = a.content_width.get();
    if win.settings().is_gtk_enable_animations() {
        assert!(previous.paintable().is_some());
    }
    sidebar_toggle.emit_clicked();
    pump(300);
    assert!(previous.paintable().is_none());
    assert!(status_menu.is_child_revealed());
    assert!(!Config::load()?.sidebar);
    check_cards(false);
    assert_eq!(a.content_width.get(), expanded_width + SIDEBAR_WIDTH);
    assert!(a.filter.is_mapped() && !tabs[2].is_mapped());
    assert_eq!(a.filter.selected(), 2);
    assert_eq!(visible_count(), 1);
    assert!(alpine_row.is_mapped());
    win.set_default_size(365, 525);
    pump(350);
    assert!(
        win.width() <= 365,
        "sidebar blocked tiling at {} px",
        win.width()
    );
    assert!(a.filter.is_mapped());
    assert_eq!(a.filter.selected(), 2);
    assert!(!tabs[2].is_mapped());
    a.filter.set_selected(4);
    assert_eq!(visible_count(), 0);
    assert!(tabs[4].is_active());
    win.set_default_size(1140, 740);
    pump(350);
    assert!(a.filter.is_mapped() && !tabs[4].is_mapped());
    sidebar_toggle.emit_clicked();
    pump(300);
    assert!(Config::load()?.sidebar);
    assert_eq!(a.content_width.get(), expanded_width);
    assert!(tabs[4].is_mapped());
    assert!(tabs[4].is_active());
    capture("no-results", 1140, 740);
    assert_eq!(a.empty.action.label().as_deref(), Some("Clear filters"));
    a.query.set_text("missing");
    a.empty.action.emit_clicked();
    assert!(a.query.text().is_empty());
    assert!(tabs[0].is_active());
    assert_eq!(visible_count(), 5);
    // A rapid reversal must settle on the most recent choice. Reduced
    // motion must not leave the previous result obscuring the live list.
    sidebar_toggle.emit_clicked();
    pump(50);
    sidebar_toggle.emit_clicked();
    pump(300);
    assert!(!status_menu.is_child_revealed());
    let settings = win.settings();
    let animations = settings.is_gtk_enable_animations();
    settings.set_gtk_enable_animations(false);
    sidebar_toggle.emit_clicked();
    assert!(status_menu.is_child_revealed());
    a.filter.set_selected(2);
    assert!(previous.paintable().is_none());
    assert_eq!(visible_count(), 1);
    a.filter.set_selected(0);
    sidebar_toggle.emit_clicked();
    assert!(!status_menu.is_child_revealed());
    settings.set_gtk_enable_animations(animations);
    for query in ["Alpine", "MAPS", &key.to_uppercase()] {
        a.query.set_text(query);
        a.refresh(false);
        assert_eq!(visible_count(), 1);
        assert!(alpine_row.is_visible());
    }
    assert!(alpine_row.grab_focus());
    assert_eq!(a.selected.get(), Some(id));
    assert!(alpine_row.has_css_class("selected"));
    a.query.set_text("Terrain data");
    a.refresh(false);
    assert_eq!(visible_count(), 0);
    assert_eq!(a.selected.get(), None);
    assert!(!alpine_row.has_css_class("selected"));
    assert!(a.empty.widget.is_visible());
    a.empty.action.emit_clicked();
    assert_eq!(a.query.text(), "");
    assert_eq!(a.filter.selected(), 0);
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
    a.filter.set_selected(4);
    a.refresh(false);
    assert_eq!(visible_count(), 1);
    assert_eq!(
        a.rows.borrow()[&id].toggle.icon_name().as_deref(),
        Some("media-playback-stop-symbolic")
    );
    a.cfg.borrow_mut().queue.clear();
    a.filter.set_selected(0);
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
        sidebar_toggle.emit_clicked();
        pump(300);
        capture("collapsed", 1140, 740);
        sidebar_toggle.emit_clicked();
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
            "window could not shrink to {name}, got {}x{}",
            win.width(),
            win.height()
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
        capture(name, width, height);
    }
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
            let view = widgets()
                .into_iter()
                .filter_map(|w| w.downcast::<gtk::TextView>().ok())
                .find(|v| v.is_mapped() && v.has_css_class("peers"))
                .unwrap();
            assert!(!view.is_editable());
            assert!(view.buffer().char_count() > 0);
            pump(1250);
            capture("peers", popup.width() + 10, popup.height() + 10);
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
    assert!(win.width() <= 365);
    for kind in ["details", "preferences", "create", "add"] {
        match kind {
            "details" => a.details(jobs(&s)[0].clone()),
            "preferences" => a.preferences(),
            "create" => a.creator(),
            _ => add_button.emit_clicked(),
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
    let dismiss = || {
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
    };
    a.query.set_text("no matches");
    a.refresh(false);
    assert!(a.empty.widget.is_visible());
    a.lookup(bare.clone(), false)?;
    a.lookup(format!("{:040x}", 42), true)?;
    assert!(!a.empty.widget.is_visible());
    assert_eq!(a.notes[2].label(), "0 queued  ·  2 pending");
    assert!(a.footer.label().ends_with("2 of 8 transfers"));
    dismiss();
    assert_eq!(a.pending.borrow().len(), 1);
    assert!(a.footer.label().ends_with("1 of 7 transfers"));
    win.set_default_size(420, 610);
    pump(300);
    assert!(a.footer.label().ends_with("1/7"));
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
    win.set_default_size(1100, 720);
    pump(250);
    dismiss();
    assert!(a.pending.borrow().is_empty());
    assert!(a.empty.widget.is_visible());
    assert_eq!(a.notes[2].label(), "0 queued  ·  6 total");
    assert!(a.footer.label().ends_with("0 of 6 transfers"));
    a.query.set_text("");
    a.refresh(false);
    let link = format!("{}&x.pe={}", bare, peer.listen_addr().unwrap());
    a.lookup(link.clone(), true)?;
    a.lookup(link.clone(), true)?;
    assert_eq!(a.pending.borrow().len(), 1);
    assert!(a.footer.label().ends_with("7 of 7 transfers"));
    pump(950);
    assert!(a.pending.borrow().is_empty());
    assert!(a.footer.label().ends_with("6 of 6 transfers"));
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
    dismiss();
    assert!(a.pending.borrow().is_empty());
    fs::remove_file(&output)?;
    a.paste_transfer();
    for _ in 0..80 {
        pump(100);
        // A loopback download can finish before GTK handles the queue update.
        if a.cfg.borrow().queue.is_empty()
            && fs::read(&output).is_ok_and(|bytes| bytes == b"Metadata discovery")
        {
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
    for (name, paused) in [("Pause all", true), ("Resume all", false)] {
        a.cfg.borrow_mut().queue.push(job.info_hash().as_string());
        descendants(win.upcast_ref())
            .into_iter()
            .filter_map(|obj| obj.downcast::<Button>().ok())
            .find(|b| b.label().as_deref() == Some(name))
            .unwrap()
            .emit_clicked();
        assert!(a.cfg.borrow().queue.is_empty());
        assert!(Config::load()?.queue.is_empty());
        for _ in 0..50 {
            if jobs(&s).iter().all(|h| h.is_paused() == paused) {
                break;
            }
            pump(20);
        }
        assert!(jobs(&s).iter().all(|h| h.is_paused() == paused));
    }

    // Keep these transfers unfinished and disconnected to make slot use
    // deterministic. A manually paused transfer must never be auto-started.
    for h in jobs(&s) {
        if h.live().is_some() && (!h.stats().finished || h.id() == alpine.id()) {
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

#[test]
#[ignore = "Run with make queue-test"]
fn queue_dispatch() -> Result<()> {
    let rt = tokio::runtime::Runtime::new()?;
    let _enter = rt.enter();
    let tmp = tempfile::tempdir()?;
    STORE.set(tmp.path().join("settings")).unwrap();
    let mut cfg = Config {
        folder: tmp.path().join("client"),
        slots: 16,
        dht: false,
        lan: false,
        ..Default::default()
    };
    let session = || {
        Session::new_with_opts(
            tmp.path().join("client"),
            SessionOptions {
                dht: None,
                listen: None,
                disable_local_service_discovery: true,
                disable_trackers: true,
                persistence: Some(librqbit::SessionPersistenceConfig::Json {
                    folder: Some(tmp.path().join("session")),
                }),
                fastresume: true,
                ..Default::default()
            },
        )
    };
    let s = rt.block_on(session())?;
    rt.block_on(async {
        for i in 0..21usize {
            let path = tmp.path().join(format!("Queue {i:03}"));
            fs::write(&path, i.to_le_bytes())?;
            let meta = path.with_extension("torrent");
            create(path, meta.clone(), vec![]).await?;
            let r = inspect(s.clone(), meta.display().to_string()).await?;
            cfg.queue.push(r.info_hash.as_string());
            let h = add(
                s.clone(),
                Arc::new(r),
                cfg.folder.clone(),
                vec![0],
                true,
                false,
            )
            .await?;
            h.wait_until_initialized().await?;
        }
        Ok::<_, anyhow::Error>(())
    })?;
    let manual = cfg.queue.pop().unwrap();
    cfg.queue.reverse();
    let order = cfg.queue.clone();
    cfg.queue.splice(..0, ["missing".into(), "0".repeat(40)]);
    cfg.save()?;
    rt.block_on(s.stop());
    drop(s);

    let app = gtk::Application::builder()
        .application_id("io.flowtorrent.QueueTest")
        .build();
    app.register(gio::Cancellable::NONE)?;
    let win = gtk::ApplicationWindow::builder().application(&app).build();
    let s = rt.block_on(session())?;
    let job = |key: &str| {
        s.get(librqbit::api::TorrentIdOrHash::parse(key).unwrap())
            .unwrap()
    };
    let start = std::time::Instant::now();
    let a = build(&win, s.clone(), Config::load()?);
    let pump_until = |done: &dyn Fn() -> bool| {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !done() && std::time::Instant::now() < deadline {
            glib::MainContext::default().iteration(true);
        }
        assert!(done());
    };
    let drain = || pump_until(&|| !a.busy.get());
    drain();
    eprintln!(
        "Restored 16 disconnected downloads in {:?}",
        start.elapsed()
    );
    assert_eq!(Config::load()?.queue, order[16..]);
    for (i, key) in order.iter().enumerate() {
        assert_eq!(job(key).live().is_some(), i < 16);
    }

    let h = job(&order[16]);
    let starting = || {
        a.starting
            .borrow()
            .as_ref()
            .is_some_and(|start| Arc::ptr_eq(&start.job, &h))
    };
    // Cancel a start and change queue order and capacity while it is in flight.
    assert!(a.change(|c| c.slots = 0));
    a.refresh(false);
    pump_until(&starting);
    a.toggle(h.clone());
    assert!(a.change(|c| {
        c.slots = 17;
        c.queue.reverse();
    }));
    drain();
    assert!(job(&order[19]).live().is_some());
    assert_eq!(
        Config::load()?.queue,
        [order[18].clone(), order[17].clone()]
    );
    assert!(a.change(|c| c.slots = 0));
    a.refresh(false);
    drain();
    assert!(Config::load()?.queue.is_empty());
    assert_eq!(jobs(&s).iter().filter(|h| h.live().is_some()).count(), 19);
    assert!(job(&manual).is_paused() && job(&order[16]).is_paused());

    let start = || {
        assert!(a.change(|c| c.queue.push(order[16].clone())));
        a.refresh(false);
        pump_until(&starting);
    };
    let click = |text: &str| {
        Window::list_toplevels()
            .iter()
            .flat_map(descendants)
            .filter_map(|w| w.downcast::<Button>().ok())
            .find(|b| {
                b.label().as_deref() == Some(text) || b.tooltip_text().as_deref() == Some(text)
            })
            .unwrap()
            .emit_clicked();
    };

    // An open details dialog cannot restore a cancelled queue entry.
    start();
    a.details(h.clone());
    a.toggle(h.clone());
    click("Queue first");
    assert!(Config::load()?.queue.is_empty());

    // A stale completion must leave a newly queued entry for the same job alone.
    assert!(a.change(|c| {
        c.slots = 1;
        c.queue.push(order[16].clone());
    }));
    drain();
    assert!(h.is_paused());
    assert_eq!(Config::load()?.queue, [order[16].clone()]);
    a.toggle(h.clone());
    assert!(a.change(|c| c.slots = 0));

    // A newer resume overrides the cancellation while the worker is finishing.
    start();
    a.toggle(h.clone());
    a.toggle(h.clone());
    drain();
    assert!(h.live().is_some());

    // The bulk worker and the queue must not both pause the same job.
    rt.block_on(s.pause(&h))?;
    start();
    click("Pause all");
    drain();
    pump_until(&|| jobs(&s).iter().all(|job| job.is_paused()));
    assert!(Config::load()?.queue.is_empty());

    // Closing the last window must finish a cancellation already in flight
    // without starting another queued job.
    start();
    a.toggle(h.clone());
    assert!(a.change(|c| c.queue.push(order[17].clone())));
    app.connect_activate(move |_| win.close());
    app.run_with_args(&["flow-queue-test"]);
    rt.block_on(s.stop());
    let restored = rt.block_on(session())?;
    for key in [&order[16], &order[17]] {
        let job = restored
            .get(librqbit::api::TorrentIdOrHash::parse(key)?)
            .unwrap();
        rt.block_on(job.wait_until_initialized())?;
        assert!(job.is_paused());
    }
    assert_eq!(Config::load()?.queue, [order[17].clone()]);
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
    let count = std::env::var("FLOW_PERF_ROWS").map_or(Ok(250), |s| s.parse::<usize>())?;
    let mut matching = 0;
    rt.block_on(async {
        for i in 0..count {
            let name = format!("Sample {i:03}");
            matching += usize::from(name.starts_with("Sample 12"));
            let path = tmp.path().join(name);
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
    appearance::install();
    let win = gtk::ApplicationWindow::builder()
        .application(&app)
        .default_width(1140)
        .default_height(740)
        .build();
    // Keep the synthetic queue out of startup dispatch, even if a benchmark
    // pumps the GTK main loop to include layout and paint.
    let queued = std::mem::take(&mut cfg.queue);
    let start = Instant::now();
    let a = build(&win, s, cfg);
    a.busy.set(true);
    a.cfg.borrow_mut().queue = queued;
    a.refresh(false);
    eprintln!(
        "{count} queued transfers, build and present: {:?}",
        start.elapsed()
    );
    assert_eq!(a.rows.borrow().len(), count);
    // Keep the queue paused while GTK processes the width-dependent refresh
    // scheduled after layout. The first paint alone misses that work.
    a.busy.set(true);
    let frame = || {
        let clock = win.frame_clock().unwrap();
        let event_loop = glib::MainLoop::new(None, false);
        let done = event_loop.clone();
        let signal = clock.connect_after_paint(move |_| done.quit());
        win.queue_draw();
        event_loop.run();
        clock.disconnect(signal);
    };
    frame();
    eprintln!("first paint: {:?}", start.elapsed());
    for _ in 0..15 {
        frame();
    }
    eprintln!("after 15 more frames: {:?}", start.elapsed());
    assert!(a.rows.borrow().values().all(|r| r.base.is_mapped()));
    assert!(!transfers::brief(a.content_width.get()));

    // Change every mapped subtitle without changing any transfer state.
    let keys = a.cfg.borrow().queue.clone();
    for key in keys {
        a.cfg.borrow_mut().tags.insert(key, "Changed".into());
    }
    let changed = Instant::now();
    a.refresh(false);
    let refresh = changed.elapsed();
    frame();
    eprintln!(
        "mapped tag change: {refresh:?}, through paint: {:?}",
        changed.elapsed()
    );

    // Change the badge and action on every mapped row, keeping jobs paused.
    let mut queue = Vec::new();
    for (action, icon) in [
        ("clear", "media-playback-start-symbolic"),
        ("restore", "media-playback-stop-symbolic"),
    ] {
        let start = Instant::now();
        std::mem::swap(&mut queue, &mut a.cfg.borrow_mut().queue);
        a.refresh(false);
        let refresh = start.elapsed();
        frame();
        eprintln!(
            "{action} queue: {refresh:?}, through paint: {:?}",
            start.elapsed()
        );
        assert!(a.rows.borrow().values().all(|row| {
            row.toggle.icon_name().as_deref() == Some(icon) && row.toggle.has_tooltip()
        }));
    }

    a.cfg.borrow_mut().tags.clear();
    for (query, expected) in [("", count), ("sample 12", matching), ("no matches", 0)] {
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
