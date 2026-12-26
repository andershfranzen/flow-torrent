use super::*;
use std::time::Instant;

struct PeerRow {
    base: Panel,
    client: Label,
    speed: Label,
    totals: Label,
    activity: Label,
    sample: Option<(Instant, u64, u64)>,
}

impl PeerRow {
    fn new(address: &str) -> Self {
        let base = panel(true, 5);
        base.add_css_class("peer");
        let endpoint = label(address, "heading");
        endpoint.set_selectable(true);
        endpoint.set_wrap(true);
        endpoint.set_wrap_mode(gtk::pango::WrapMode::Char);
        let client = label("", "dim");
        clip(&client);
        let speed = label("", "mint");
        let totals = label("", "dim");
        let activity = label("", "dim");
        for l in [&speed, &totals, &activity] {
            l.set_wrap(true);
        }
        let top = panel(false, 10);
        top.append(&endpoint);
        client.set_xalign(1.);
        top.append(&client);
        base.append(&top);
        base.append(&speed);
        base.append(&totals);
        base.append(&activity);
        Self {
            base,
            client,
            speed,
            totals,
            activity,
            sample: None,
        }
    }

    fn update(&mut self, now: Instant, client: &str, down: u64, up: u64) {
        if self.client.text() != client {
            self.client.set_label(client);
            self.client.set_tooltip_text(Some(client));
        }
        let last = self.sample.replace((now, down, up));
        let rates = match last {
            Some((then, rx, tx)) if now > then && now - then < Duration::from_secs(3) => {
                let elapsed = (now - then).as_secs_f64();
                let rate =
                    |new: u64, old| size((new.saturating_sub(old) as f64 / elapsed).round() as u64);
                format!("↓ {}/s     ↑ {}/s", rate(down, rx), rate(up, tx))
            }
            _ => "Measuring speed…".into(),
        };
        if self.speed.label() != rates {
            self.speed.set_label(&rates);
        }
        if last.is_none_or(|(_, rx, tx)| (rx, tx) != (down, up)) {
            self.totals
                .set_label(&format!("{} received  ·  {} sent", size(down), size(up)));
        }
    }
}

// Keep each selectable address stable while the rates change. Only sample
// when the Peers page is visible, and remove departed peers on refresh.
pub(super) fn peer_page(page: &Panel) -> impl Fn(&Job) + Clone + use<> {
    let summary = label("", "dim");
    summary.set_selectable(true);
    summary.set_wrap(true);
    page.append(&summary);
    let list = panel(true, 8);
    page.append(&scroll(&list));
    let rows = Rc::new(RefCell::new(HashMap::<String, PeerRow>::new()));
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
        let mut rows = rows.borrow_mut();
        rows.retain(|address, row| {
            let keep = peers.contains_key(address);
            if !keep {
                list.remove(&row.base);
            }
            keep
        });
        let mut peers: Vec<_> = peers.into_iter().collect();
        peers.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        let now = Instant::now();
        for (addr, peer) in peers {
            let row = rows.entry(addr).or_insert_with_key(|addr| {
                let row = PeerRow::new(addr);
                list.append(&row.base);
                row
            });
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
            if row.activity.label() != activity {
                row.activity.set_label(&activity);
            }
            row.update(
                now,
                &desc,
                peer.counters.fetched_bytes,
                peer.counters.uploaded_bytes,
            );
        }
    }
}
