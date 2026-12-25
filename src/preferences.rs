use super::*;

/// A shared size group measures the editor column across all three pages,
/// including controls that are currently behind another tab.
pub struct Form {
    group: gtk::SizeGroup,
    window: Window,
}
impl Form {
    pub fn new(window: &Window) -> Self {
        Self {
            group: gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal),
            window: window.clone(),
        }
    }
    fn field(&self, page: &Panel, title: &str, widget: &impl IsA<gtk::Widget>) {
        let line = panel(false, 8);
        line.add_css_class("adaptive");
        let text = label(title, "");
        text.set_wrap(true);
        flex(&text);
        text.set_mnemonic_widget(Some(widget));
        line.append(&text);
        widget.add_css_class("editor");
        widget.set_size_request(224, 38);
        widget.set_hexpand(false);
        widget.set_valign(gtk::Align::Center);
        self.group.add_widget(widget);
        line.append(widget);
        page.append(&line)
    }
    pub fn number(&self, page: &Panel, title: &str, n: u32, max: u32) -> gtk::SpinButton {
        let spin = gtk::SpinButton::with_range(0., max as f64, 1.);
        spin.set_numeric(true);
        spin.set_value(n as f64);
        spin.set_width_chars(7);
        spin.set_alignment(0.5);
        self.field(page, title, &spin);
        spin
    }
    pub fn choice(&self, page: &Panel, title: &str, items: &[String], index: u32) -> gtk::DropDown {
        let names = items.iter().map(String::as_str).collect::<Vec<_>>();
        let choice = gtk::DropDown::from_strings(&names);
        choice.set_selected(index);
        self.field(page, title, &choice);
        choice
    }
    pub fn directory(&self, page: &Panel, title: &str, value: &str) -> gtk::Entry {
        let field = gtk::Entry::new();
        field.set_width_chars(8);
        field.set_max_width_chars(10);
        field.set_text(value);
        field.set_placeholder_text(Some("Disabled"));
        field.set_secondary_icon_name(Some("folder-open-symbolic"));
        field.set_icon_tooltip_text(gtk::EntryIconPosition::Secondary, Some("Choose folder"));
        let parent = self.window.downgrade();
        field.connect_icon_press(move |e, _| {
            let Some(parent) = parent.upgrade() else {
                return;
            };
            let e = e.clone();
            glib::spawn_future_local(async move {
                let picker = gtk::FileDialog::new();
                let path = PathBuf::from(e.text().as_str());
                if path.is_dir() {
                    picker.set_initial_folder(Some(&gio::File::for_path(path)))
                }
                if let Ok(folder) = picker.select_folder_future(Some(&parent)).await
                    && let Some(path) = folder.path()
                {
                    e.set_text(&path.display().to_string())
                }
            });
        });
        field.set_tooltip_text(Some(value));
        field.connect_changed(|e| e.set_tooltip_text(Some(&e.text())));
        self.field(page, title, &field);
        field
    }
    pub fn switch(&self, page: &Panel, title: &str, hint: &str, on: bool) -> gtk::Switch {
        let row = panel(false, 12);
        row.add_css_class("setting-toggle");
        let text = label(title, "");
        text.set_wrap(true);
        flex(&text);
        let switch = gtk::Switch::builder()
            .active(on)
            .valign(gtk::Align::Center)
            .build();
        text.set_mnemonic_widget(Some(&switch));
        row.set_tooltip_text(Some(hint));
        row.append(&text);
        row.append(&switch);
        page.append(&row);
        switch
    }
}
pub fn interfaces(current: &str) -> Vec<String> {
    let mut names = vec![];
    if let Ok(devices) = std::fs::read_dir("/sys/class/net") {
        names.extend(
            devices
                .flatten()
                .filter_map(|entry| entry.file_name().into_string().ok()),
        );
    }
    if !current.is_empty() && !names.iter().any(|name| name == current) {
        names.push(current.to_owned())
    }
    names.sort();
    names.insert(0, "Any interface".into());
    names
}
pub fn note(panel: &Panel, text: &str) {
    let l = label(text, "dim");
    l.set_wrap(true);
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    l.add_css_class("help");
    panel.append(&l)
}
