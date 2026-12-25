use super::*;
use librqbit::Magnet;

/// Each lookup owns its cancellation handle. Closing or editing the row drops
/// the metadata request without interrupting the rest of the session.
impl App {
    pub fn lookup(self: &Ui, source: String) -> Result<()> {
        let magnet = Magnet::parse(&source)?;
        let hash = magnet
            .as_id20()
            .ok_or_else(|| anyhow::anyhow!("Flow currently supports v1 and hybrid magnets only"))?;
        let key = hash.as_string();
        if let Some(h) = jobs(&self.session)
            .into_iter()
            .find(|h| h.info_hash() == hash)
        {
            self.details(h);
            return Ok(());
        }
        if !self.pending.borrow_mut().insert(key.clone()) {
            self.notify("Already finding this torrent");
            return Ok(());
        }
        let name = magnet.name.unwrap_or_else(|| key.clone());
        let trackers = magnet
            .trackers
            .iter()
            .filter(|t| {
                url::Url::parse(t).is_ok_and(|u| matches!(u.scheme(), "udp" | "http" | "https"))
            })
            .count();
        let direct = peer_hints(&source).len();
        let block = panel(false, 12);
        block.add_css_class("lookup");
        let body = panel(true, 6);
        flex(&body);
        block.append(&body);
        let heading = panel(false, 9);
        let spin = gtk::Spinner::new();
        spin.start();
        heading.append(&spin);
        let title = label(&name, "heading");
        clip(&title);
        title.set_tooltip_text(Some(&key));
        heading.append(&title);
        body.append(&heading);
        let status = label("Finding peers…", "mint");
        status.set_wrap(true);
        body.append(&status);
        let note = label("", "dim");
        note.set_wrap(true);
        note.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        body.append(&note);
        let actions = panel(false, 6);
        actions.set_valign(gtk::Align::Center);
        if self.win.width() < 370 {
            actions.set_orientation(Vertical)
        }
        block.append(&actions);
        block.set_orientation(if self.win.width() < 660 {
            Vertical
        } else {
            Horizontal
        });
        self.lookups.prepend(&block);
        self.refresh(false);
        fade(&block);
        let started = std::time::Instant::now();
        let session = self.session.clone();
        let request = source.clone();
        let no_source =
            trackers == 0 && direct == 0 && session.get_dht().is_none() && !self.lan_enabled;
        let task = tokio::spawn(async move {
            anyhow::ensure!(
                !no_source,
                "No discovery sources. Enable DHT in Network settings and restart Flow, or use a link with a tracker."
            );
            inspect(session, request).await
        });
        let active = Rc::new(Cell::new(true));
        let close = Rc::new({
            let app = self.clone();
            let weak = block.downgrade();
            let abort = task.abort_handle();
            let active = active.clone();
            move || {
                active.set(false);
                abort.abort();
                if let Some(row) = weak.upgrade()
                    && row.parent().is_some()
                {
                    app.lookups.remove(&row);
                    app.pending.borrow_mut().remove(&key);
                    app.refresh(false);
                }
            }
        });
        let primary = Button::with_label("Retry");
        primary.set_visible(false);
        primary.add_css_class("accent");
        actions.append(&primary);
        let app = self.clone();
        let dismiss = close.clone();
        let edit = source.clone();
        actions.append(&button("Edit link", move || {
            dismiss();
            app.edit_source(edit.clone());
        }));
        let dismiss = close.clone();
        let cancel = button("Cancel", move || dismiss());
        cancel.add_css_class("flat");
        actions.append(&cancel);
        let app = self.clone();
        let running = active.clone();
        let detail = note.clone();
        let state = status.clone();
        let update = move || {
            if !running.get() {
                return glib::ControlFlow::Break;
            }
            let elapsed = started.elapsed().as_secs();
            let nodes = app.session.get_dht().map(|d| {
                let s = d.stats();
                s.routing_table_size + s.routing_table_size_v6
            });
            let mut sources = vec![];
            if let Some(n) = nodes {
                sources.push(format!("DHT · {n} nodes"))
            }
            if app.lan_enabled {
                sources.push("LAN".into())
            }
            if direct > 0 {
                sources.push(format!("{direct} direct"))
            }
            sources.push(match trackers {
                0 => "No trackers".into(),
                1 => "1 tracker".into(),
                n => format!("{n} trackers"),
            });
            state.set_label(&format!(
                "Finding peers  ·  {elapsed}s  ·  {}",
                sources.join("  ·  ")
            ));
            detail.set_label(if trackers==0&&direct==0&&nodes.is_none(){"DHT is off. Only local peers can respond. Enable DHT in Network settings and restart Flow for internet discovery."}else if nodes==Some(0)&&elapsed>8{"DHT is still connecting. Check UDP connectivity and the selected network interface."}
            else if elapsed>=15{"No peer has returned the file list yet. You can keep using Flow or edit the link to add a trusted tracker."}
            else if trackers==0&&direct==0{"This link has no tracker. Waiting for a peer to supply the file list."}
            else{"Waiting for a peer to supply the file list."});
            glib::ControlFlow::Continue
        };
        let _ = update();
        glib::timeout_add_seconds_local(1, update);
        let app = self.clone();
        glib::spawn_future_local(async move {
            let result = task.await;
            if !active.replace(false) {
                return;
            }
            spin.stop();
            spin.set_visible(false);
            cancel.set_label("Dismiss");
            primary.set_visible(true);
            match result.map_err(anyhow::Error::from).and_then(|r| r) {
                Ok(meta) => {
                    let meta = Arc::new(meta);
                    primary.set_label("Review files");
                    status.set_label("File list ready");
                    let count = meta.info.iter_file_details().count();
                    note.set_label(&format!(
                        "{count} {}  ·  {}",
                        if count == 1 { "file" } else { "files" },
                        size(meta.info.iter_file_lengths().sum())
                    ));
                    primary.connect_clicked(move |_| {
                        close();
                        app.review(meta.clone());
                    });
                }
                Err(e) => {
                    status.remove_css_class("mint");
                    status.add_css_class("danger");
                    status.set_label("Couldn’t retrieve the file list");
                    note.set_label(&format!("{e:#}"));
                    primary.connect_clicked(move |_| {
                        close();
                        if let Err(e) = app.lookup(source.clone()) {
                            error(&app.win, e)
                        }
                    });
                }
            }
        });
        Ok(())
    }
}
