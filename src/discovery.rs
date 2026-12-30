use super::*;
use librqbit::Magnet;

pub(super) fn tracker_consent() -> gtk::AlertDialog {
    let prompt = gtk::AlertDialog::builder()
        .message("Share this info hash with OpenTrackr?")
        .detail("The public tracker at tracker.opentrackr.org will see your IP address and this torrent’s info hash. Flow will keep using this tracker for the transfer. Only use this for public torrents.")
        .cancel_button(0)
        .default_button(0)
        .build();
    prompt.set_buttons(&["Cancel", "Use tracker"]);
    prompt
}

fn with_public_tracker(source: &str) -> Result<String> {
    let mut link = if source.starts_with("magnet:") {
        url::Url::parse(source)?
    } else {
        url::Url::parse(&format!("magnet:?xt=urn:btih:{source}"))?
    };
    link.query_pairs_mut().append_pair("tr", PUBLIC_TRACKER);
    Ok(link.into())
}

pub(super) fn adapt_lookup(row: &Panel, width: i32) {
    // Reserve room for Retry and Dismiss even before a lookup finishes.
    row.set_orientation(if width < 760 { Vertical } else { Horizontal });
    if let Some(actions) = row.last_child().and_downcast::<Panel>() {
        actions.set_orientation(if width < 490 { Vertical } else { Horizontal });
    }
}

/// Each lookup owns its cancellation handle. Closing or editing the row drops
/// the metadata request without interrupting the rest of the session.
impl App {
    pub fn lookup(self: &Ui, source: String, review: bool) -> Result<()> {
        let magnet = Magnet::parse(&source)?;
        let hash = magnet
            .as_id20()
            .ok_or_else(|| anyhow::anyhow!("Flow currently supports v1 and hybrid magnets only"))?;
        let key = hash.as_string();
        if let Some(h) = self.session.get(hash.into()) {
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
        let status = label("Finding peers…", "download");
        status.set_wrap(true);
        status.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        body.append(&status);
        let note = label("", "dim");
        note.set_wrap(true);
        note.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        body.append(&note);
        let actions = panel(false, 6);
        actions.set_valign(gtk::Align::Center);
        block.append(&actions);
        adapt_lookup(&block, self.content_width.get());
        self.lookups.prepend(&block);
        self.update_lookup_summary(self.cfg.borrow().queue.len());
        // A newly pasted magnet should be visible even from deep in a long list.
        self.transfers.vadjustment().set_value(0.);
        let started = std::time::Instant::now();
        let session = self.session.for_task();
        let progress = session.get_dht().map(|d| d.watch_lookup(hash));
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
            move |added| {
                active.set(false);
                abort.abort();
                if let Some(row) = weak.upgrade()
                    && row.parent().is_some()
                {
                    app.lookups.remove(&row);
                    app.pending.borrow_mut().remove(&key);
                    if added {
                        app.refresh(true);
                    } else {
                        app.update_lookup_summary(app.cfg.borrow().queue.len());
                    }
                }
            }
        });
        let primary = Button::with_label("Retry");
        primary.set_visible(false);
        primary.add_css_class("accent");
        actions.append(&primary);
        let extra = Button::with_label("Try public tracker…");
        extra.set_visible(trackers == 0);
        extra.set_tooltip_text(Some("Ask OpenTrackr for peer addresses for this torrent"));
        let app = self.clone();
        let dismiss = close.clone();
        let original = source.clone();
        let can_retry = active.clone();
        extra.connect_clicked(move |_| {
            let confirm = tracker_consent();
            let app = app.clone();
            let original = original.clone();
            let dismiss = dismiss.clone();
            let can_retry = can_retry.clone();
            glib::spawn_future_local(async move {
                // A lookup can resolve or be dismissed while the prompt is open.
                if confirm.choose_future(Some(&app.win)).await != Ok(1) || !can_retry.get() {
                    return;
                }
                if let Err(e) = with_public_tracker(&original).and_then(|link| {
                    dismiss(false);
                    app.lookup(link, review)
                }) {
                    error(&app.win, e)
                }
            });
        });
        actions.append(&extra);
        let app = self.clone();
        let dismiss = close.clone();
        let edit = source.clone();
        let edit_button = button("Edit link", move || {
            dismiss(false);
            app.source_dialog(edit.clone(), false, review);
        });
        actions.append(&edit_button);
        let dismiss = close.clone();
        let cancel = button("Cancel", move || dismiss(false));
        cancel.add_css_class("flat");
        actions.append(&cancel);
        let app = self.clone();
        let detail = note.clone();
        let state = status.clone();
        let mut sources = vec![];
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
        let sources = sources.join("  ·  ");
        let update = move || {
            let elapsed = started.elapsed().as_secs();
            let nodes = app.nodes.get();
            let dht = nodes.map_or_else(String::new, |(good, total)| {
                format!("DHT {good}/{total} responsive  ·  ")
            });
            let (replies, peers, refreshes) =
                progress.as_ref().map(|p| p.counts()).unwrap_or_default();
            let phase = if peers > 0 {
                "Getting file list"
            } else {
                "Finding peers"
            };
            state.set_label(&format!("{phase}  ·  {elapsed}s  ·  {dht}{sources}"));
            let progress_text;
            let message = if peers > 0 {
                progress_text = format!(
                    "DHT found {peers} peer {}. Waiting for a verified file list.",
                    if peers == 1 { "address" } else { "addresses" }
                );
                &progress_text
            } else if refreshes > 0 {
                "No peer addresses from DHT yet. Retrying with fresh DHT contacts."
            } else if replies > 0 {
                progress_text = format!(
                    "{replies} DHT {} for this magnet. No peer addresses yet.",
                    if replies == 1 { "reply" } else { "replies" }
                );
                &progress_text
            } else if trackers == 0 && direct == 0 && nodes.is_none() {
                "DHT is off. Only local peers can respond. Enable DHT in Network settings and restart Flow for internet discovery."
            } else if matches!(nodes, Some((0, _))) && elapsed >= 10 && trackers == 0 {
                "No DHT nodes have responded. Check UDP connectivity or try a tracker for a public torrent."
            } else if elapsed >= 15 && trackers == 0 {
                "DHT nodes are not torrent peers. No peer has supplied the file list. Try a tracker if this is a public torrent."
            } else if elapsed >= 15 {
                "No peer has returned the file list yet. You can keep using Flow or edit the tracker."
            } else if trackers == 0 && direct == 0 {
                "This link has no tracker. Waiting for a peer to supply the file list."
            } else {
                "Waiting for a peer to supply the file list."
            };
            detail.set_label(message);
            glib::ControlFlow::Continue
        };
        let _ = update();
        let timer = glib::timeout_add_seconds_local(1, update);
        let app = self.clone();
        glib::spawn_future_local(async move {
            let result = task.await;
            timer.remove();
            if !active.get() {
                return;
            }
            spin.stop();
            spin.set_visible(false);
            cancel.set_label("Dismiss");
            match result.map_err(anyhow::Error::from).and_then(|r| r) {
                Ok(meta) => {
                    active.set(false);
                    extra.set_visible(false);
                    let meta = Arc::new(meta);
                    if review {
                        close(false);
                        app.review(meta);
                        return;
                    }
                    // Commit via the same paused queue as watched-folder imports.
                    // Queue promotion enforces the slot limit even for simultaneous pastes.
                    cancel.set_visible(false);
                    edit_button.set_visible(false);
                    status.set_label("Adding transfer…");
                    note.set_label("File list verified. Preparing the selected files.");
                    let dest = default_destination(app.cfg.borrow().folder.clone(), &meta);
                    let files = meta
                        .only_files
                        .clone()
                        .unwrap_or_else(|| (0..meta.info.iter_file_details().count()).collect());
                    let result = tokio::spawn(add(
                        app.session.for_task(),
                        meta.clone(),
                        dest,
                        files,
                        true,
                        false,
                    ))
                    .await;
                    match result.map_err(anyhow::Error::from).and_then(|r| r) {
                        Ok(job) => {
                            let key = job.info_hash().as_string();
                            app.change(|cfg| cfg.queue.push(key));
                            close(true);
                        }
                        Err(e) => {
                            status.remove_css_class("download");
                            status.add_css_class("danger");
                            status.set_label("Couldn’t add transfer");
                            note.set_label(&format!("{e:#}"));
                            cancel.set_visible(true);
                            primary.set_label("Review files");
                            primary.set_visible(true);
                            primary.connect_clicked(move |_| {
                                close(false);
                                app.review(meta.clone());
                            });
                        }
                    }
                }
                Err(e) => {
                    status.remove_css_class("download");
                    status.add_css_class("danger");
                    status.set_label("Couldn’t retrieve the file list");
                    primary.set_visible(true);
                    note.set_label(&format!("{e:#}"));
                    primary.connect_clicked(move |_| {
                        close(false);
                        if let Err(e) = app.lookup(source.clone(), review) {
                            error(&app.win, e)
                        }
                    });
                }
            }
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tracker_retry_preserves_identity_and_existing_parameters() {
        let hash = "1234567890abcdef1234567890abcdef12345678";
        for link in [
            hash.to_string(),
            format!("magnet:?xt=urn:btih:{hash}&dn=Test%20torrent&so=1"),
        ] {
            let result = with_public_tracker(&link).unwrap();
            let parsed = Magnet::parse(&result).unwrap();
            assert_eq!(parsed.as_id20().unwrap().as_string(), hash);
            assert_eq!(parsed.trackers, vec![PUBLIC_TRACKER]);
            if link.starts_with("magnet:") {
                assert_eq!(parsed.name.as_deref(), Some("Test torrent"));
                assert_eq!(parsed.get_select_only(), Some(vec![1]));
            }
        }
    }
}
