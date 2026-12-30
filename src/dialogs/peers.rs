use super::*;
use std::time::Instant;

pub(super) fn peer_page(page: &Panel) -> impl Fn(&Job) + Clone + use<> {
    let summary = label("", "dim");
    page.append(&summary);
    let list = Rc::new(PeerList::new(page));
    let samples = Rc::new(RefCell::new(HashMap::new()));
    move |job: &Job| {
        let live = job.live();
        let downloading = live
            .as_ref()
            .and_then(|l| l.get_hns())
            .is_some_and(|n| !n.finished());
        let peers = live
            .map(|live| live.per_peer_stats_snapshot(Default::default()).peers)
            .unwrap_or_default();
        let count = peers.len();
        let text = match count {
            0 => "No connected peers".into(),
            1 => "1 connected peer".into(),
            n => format!("{n} connected peers"),
        };
        if summary.text() != text {
            summary.set_label(&text);
        }
        let mut samples = samples.borrow_mut();
        samples.retain(|address, _| peers.contains_key(address));
        let now = Instant::now();
        let mut lines = Vec::with_capacity(count);
        for (addr, peer) in peers {
            let kind = match peer.conn_kind.map(|c| c.to_string()).as_deref() {
                Some("tcp") => "TCP",
                Some("uTP") => "µTP",
                Some("socks") => "SOCKS",
                _ => "",
            };
            let client = peer
                .client_name
                .unwrap_or_default()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let desc = if kind.is_empty() {
                client
            } else if client.is_empty() {
                kind.to_owned()
            } else {
                format!("{kind}  ·  {client}")
            };
            let direction = if peer.incoming {
                "Incoming"
            } else {
                "Outgoing"
            };
            let mut activity = direction.to_owned();
            if peer.seeder {
                activity.push_str("  ·  Seeder");
            }
            if downloading {
                activity.push_str("  ·  ");
                activity.push_str(&match peer.pending_requests {
                    0 if peer.choked => "Waiting for a slot".into(),
                    0 => "No pending requests".into(),
                    1 => "1 pending request".into(),
                    n => format!("{n} pending requests"),
                });
            }
            let down = peer.counters.fetched_bytes;
            let up = peer.counters.uploaded_bytes;
            let last = samples.insert(addr.clone(), (now, down, up));
            let rates = match last {
                Some((then, rx, tx)) if now > then && now - then < Duration::from_secs(3) => {
                    let elapsed = (now - then).as_secs_f64();
                    let rate = |new: u64, old| {
                        size((new.saturating_sub(old) as f64 / elapsed).round() as u64)
                    };
                    format!("↓ {}/s     ↑ {}/s", rate(down, rx), rate(up, tx))
                }
                _ => "Measuring speed…".into(),
            };
            lines.push(format!(
                "{addr}    {desc}\n{activity}\n{rates}    ·    {} received  ·  {} sent",
                size(down),
                size(up)
            ));
        }
        list.update(lines);
    }
}

pub(super) struct PeerList {
    buffer: gtk::TextBuffer,
    previous: RefCell<Vec<String>>,
}

impl PeerList {
    pub(super) fn new(page: &Panel) -> Self {
        let view = gtk::TextView::builder()
            .editable(false)
            .cursor_visible(false)
            .css_classes(["peers"])
            .build();
        let buffer = view.buffer();
        buffer.set_enable_undo(false);
        page.append(
            &gtk::ScrolledWindow::builder()
                .child(&view)
                .vexpand(true)
                .build(),
        );
        Self {
            buffer,
            previous: RefCell::default(),
        }
    }

    pub(super) fn update(&self, mut lines: Vec<String>) {
        if lines.is_empty() {
            lines.push("No connected peers".into());
        }
        lines.sort_unstable();
        let mut previous = self.previous.borrow_mut();
        if *previous == lines {
            return;
        }

        // Replacing the whole buffer resets the scroll position. Keep unchanged
        // paragraphs laid out and leave selected addresses alone as counters move.
        let buffer = &self.buffer;
        let selected = buffer
            .selection_bounds()
            .map(|(a, b)| buffer.text(&a, &b, false));
        let mut offset = 0;
        for (old, new) in previous.iter().zip(&lines) {
            if old != new {
                let prefix: usize = old
                    .chars()
                    .zip(new.chars())
                    .take_while(|(a, b)| a == b)
                    .map(|(c, _)| c.len_utf8())
                    .sum();
                let mut start =
                    buffer.iter_at_offset(offset + new[..prefix].chars().count() as i32);
                let mut end = buffer.iter_at_offset(offset + old.chars().count() as i32);
                buffer.delete(&mut start, &mut end);
                buffer.insert(&mut start, &new[prefix..]);
            }
            // GTK offsets count Unicode characters, including the newline between peers.
            offset += new.chars().count() as i32 + 1;
        }
        if previous.len() > lines.len() {
            buffer.delete(
                &mut buffer.iter_at_offset(offset - 1),
                &mut buffer.end_iter(),
            );
        } else if previous.len() < lines.len() {
            let mut end = buffer.end_iter();
            if !previous.is_empty() {
                buffer.insert(&mut end, "\n");
            }
            buffer.insert(&mut end, &lines[previous.len()..].join("\n"));
        }
        // Edits can move GTK's selection marks onto a different peer. Follow a
        // selected address across row shifts and clear any other changed selection.
        if let Some(text) = selected
            && !buffer
                .selection_bounds()
                .is_some_and(|(a, b)| buffer.text(&a, &b, false) == text)
        {
            let mut offset = 0;
            let position = lines.iter().find_map(|line| {
                if line
                    .split_once("    ")
                    .is_some_and(|(address, _)| address == text.as_str())
                {
                    return Some(offset);
                }
                offset += line.chars().count() as i32 + 1;
                None
            });
            if let Some(start) = position {
                let end = start + text.chars().count() as i32;
                buffer.select_range(&buffer.iter_at_offset(start), &buffer.iter_at_offset(end));
            } else {
                buffer.place_cursor(&buffer.start_iter());
            }
        }
        *previous = lines;
    }
}

#[test]
#[ignore = "Run under Xvfb with a private clipboard"]
fn peer_refresh() -> Result<()> {
    gtk::init()?;
    let page = panel(true, 12);
    let list = PeerList::new(&page);
    let scroll = page
        .first_child()
        .unwrap()
        .downcast::<gtk::ScrolledWindow>()
        .unwrap();
    let view = scroll.child().unwrap().downcast::<gtk::TextView>().unwrap();
    let window = Window::builder()
        .child(&page)
        .default_width(340)
        .default_height(220)
        .build();
    window.present();
    let pump = || {
        let event_loop = glib::MainLoop::new(None, false);
        let done = event_loop.clone();
        glib::timeout_add_local_once(Duration::from_millis(100), move || done.quit());
        event_loop.run();
    };
    let buffer = &list.buffer;
    let check = |mut rows: Vec<String>| {
        list.update(rows.clone());
        pump();
        rows.sort_unstable();
        let expected = if rows.is_empty() {
            "No connected peers".into()
        } else {
            rows.join("\n")
        };
        assert_eq!(
            buffer.text(&buffer.start_iter(), &buffer.end_iter(), false),
            expected
        );
    };
    check(vec![]);
    let mut rows: Vec<_> = (0..250)
        .rev()
        .map(|n| format!("[2001:db8::{n:03}]:6881    客户端 very long client name with version 2.0.8    ↓ 1 KiB    ↑ 0 B"))
        .collect();
    check(rows.clone());
    assert!(view.is_mapped() && !view.is_editable() && !buffer.enables_undo());
    assert!(window.width() <= 340);
    assert!(scroll.hadjustment().upper() > scroll.hadjustment().page_size());
    let v = scroll.vadjustment();
    v.set_value(1203.);
    pump();
    assert_eq!(v.value(), 1203.);
    let start = buffer.iter_at_line(80).unwrap();
    let mut end = start;
    end.forward_chars(20);
    buffer.select_range(&start, &end);
    check(rows.clone());
    for line in &mut rows {
        *line = line.replace("1 KiB", "125.3 MiB");
    }
    check(rows.clone());
    assert_eq!(v.value(), 1203.);
    view.emit_copy_clipboard();
    let clipboard = glib::MainContext::default().block_on(view.clipboard().read_text_future())?;
    assert_eq!(clipboard.as_deref(), Some("[2001:db8::080]:6881"));
    rows.sort_unstable();
    rows.remove(230);
    check(rows.clone());
    assert_eq!(v.value(), 1203.);
    // A row shifting under a selection cannot change the copied address.
    rows.remove(0);
    check(rows.clone());
    let (a, b) = buffer.selection_bounds().unwrap();
    assert_eq!(buffer.text(&a, &b, false), "[2001:db8::080]:6881");
    rows.remove(79);
    check(rows.clone());
    assert!(buffer.selection_bounds().is_none());
    rows.truncate(2);
    check(rows);
    assert_eq!(v.value(), 0.);
    check(vec![]);
    check(vec!["é\n示例".into(), "α".into()]);
    check(vec!["é\n測試".into(), "β".into(), "γ".into()]);
    buffer.select_range(&buffer.start_iter(), &buffer.end_iter());
    view.emit_copy_clipboard();
    let clipboard = glib::MainContext::default().block_on(view.clipboard().read_text_future())?;
    assert_eq!(clipboard.as_deref(), Some("é\n測試\nβ\nγ"));
    window.close();
    Ok(())
}
