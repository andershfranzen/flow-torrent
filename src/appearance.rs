//! Horizon colors for standalone GTK, including systems without GNOME schemas.
use gtk::{gdk, gio, glib, prelude::*};
use std::rc::Rc;

fn preference(schema: &str, key: &str) -> Option<gio::Settings> {
    let schema = gio::SettingsSchemaSource::default()?.lookup(schema, true)?;
    schema
        .has_key(key)
        .then(|| gio::Settings::new_full(&schema, gio::SettingsBackend::NONE, None))
}

// GTK added these properties in 4.20. Keep the 4.12 runtime baseline.
fn interface(settings: &gtk::Settings, property: &str) -> Option<String> {
    settings.find_property(property)?;
    glib::EnumValue::from_value(&settings.property_value(property))
        .map(|(_, v)| v.nick().to_owned())
}

fn palette(dark: bool, accent: &str) -> String {
    // Desktop accent ink for Day, then Dusk. The lighter shade also fills
    // primary actions, which always use dark text.
    let (day, dusk) = match accent {
        "blue" => ("#345eb9", "#96baff"),
        "teal" => ("#006e76", "#6ddad5"),
        "green" => ("#327342", "#91dca2"),
        "yellow" => ("#886100", "#f7cf71"),
        "red" => ("#b43144", "#ff979f"),
        "pink" => ("#a33470", "#f9a0cb"),
        "purple" => ("#7243b8", "#c5a5ff"),
        "slate" => ("#4b607b", "#afc3df"),
        "brown" => ("#845235", "#deb394"),
        _ => ("#a23e0c", "#ff9566"),
    };
    let ink = if dark { dusk } else { day };
    let colors = if dark {
        "@define-color page #17171f;
         @define-color text #f7f7fa;
         @define-color secondary #bdbdc8;
         @define-color surface #24242e;
         @define-color sidebar #1e1e27;
         @define-color outline #373741;
         @define-color download #5acbc4;
         @define-color upload #8dabed;
         @define-color error #ff979f;"
    } else {
        "@define-color page #f7f7fa;
         @define-color text #24242e;
         @define-color secondary #595963;
         @define-color surface #ffffff;
         @define-color sidebar #efeff3;
         @define-color outline #dfdfe5;
         @define-color download #006e76;
         @define-color upload #345eb9;
         @define-color error #b43144;"
    };
    format!("{colors}\n@define-color focus {ink};\n@define-color tint {dusk};\n")
}

pub fn install() {
    let display = gdk::Display::default().unwrap();
    let settings = gtk::Settings::for_display(&display);
    let provider = gtk::CssProvider::new();
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    let desktop = "org.gnome.desktop.interface";
    let scheme = preference(desktop, "color-scheme");
    let accent = preference(desktop, "accent-color");
    let contrast = preference("org.gnome.desktop.a11y.interface", "high-contrast");
    let refresh = Rc::new({
        let scheme = scheme.clone();
        let accent = accent.clone();
        let contrast = contrast.clone();
        move |settings: &gtk::Settings| {
            let theme = std::env::var("GTK_THEME")
                .unwrap_or_else(|_| settings.gtk_theme_name().unwrap_or_default().into())
                .to_lowercase();
            let high_contrast = theme.starts_with("highcontrast")
                || interface(settings, "gtk-interface-contrast").as_deref() == Some("more")
                || contrast
                    .as_ref()
                    .is_some_and(|p| p.boolean("high-contrast"));
            let mut css = String::from(include_str!("layout.css"));
            if !high_contrast {
                let dark = theme.ends_with("dark")
                    || settings.is_gtk_application_prefer_dark_theme()
                    || match interface(settings, "gtk-interface-color-scheme").as_deref() {
                        Some("dark") => true,
                        Some("light") => false,
                        _ => scheme
                            .as_ref()
                            .is_some_and(|p| p.string("color-scheme") == "prefer-dark"),
                    };
                let name = accent.as_ref().map(|p| p.string("accent-color"));
                css.push_str(&palette(dark, name.as_deref().unwrap_or("orange")));
                css.push_str(include_str!("style.css"));
                if settings.is_gtk_enable_animations() {
                    css.push_str(include_str!("motion.css"));
                }
            }
            provider.load_from_string(&css);
        }
    });
    refresh(&settings);
    for (prefs, key) in [
        (scheme, "color-scheme"),
        (accent, "accent-color"),
        (contrast, "high-contrast"),
    ] {
        if let Some(prefs) = prefs {
            let weak = settings.downgrade();
            let update = Rc::downgrade(&refresh);
            prefs.connect_changed(Some(key), move |_, _| {
                if let (Some(settings), Some(update)) = (weak.upgrade(), update.upgrade()) {
                    update(&settings);
                }
            });
        }
    }
    settings.connect_notify_local(None, move |settings, prop| {
        if matches!(
            prop.name(),
            "gtk-theme-name"
                | "gtk-interface-contrast"
                | "gtk-interface-color-scheme"
                | "gtk-application-prefer-dark-theme"
                | "gtk-enable-animations"
        ) {
            refresh(settings);
        }
    });
}
