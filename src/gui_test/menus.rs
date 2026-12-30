use super::*;

pub(super) fn check(app: &Ui, job: &Job, pump: &impl Fn(u64)) {
    let (row, menu) = {
        let rows = app.rows.borrow();
        let row = &rows[&job.id()];
        let menu = row
            .actions
            .last_child()
            .unwrap()
            .downcast::<gtk::MenuButton>()
            .unwrap();
        (row.base.clone(), menu)
    };
    let controllers = row.observe_controllers();
    let secondary = controllers
        .iter::<glib::Object>()
        .filter_map(|c| c.unwrap().downcast::<gtk::GestureClick>().ok())
        .find(|c| c.button() == gdk::BUTTON_SECONDARY)
        .unwrap();
    // Exercise the gesture and the resulting native popup, including its
    // position on a real row. Near the right edge GTK slides the menu left
    // to keep it on screen, but the click still lies on its horizontal span.
    for (x, y) in [
        (25, 5),
        (row.width() / 2, row.height() - 5),
        (row.width() - 12, 12),
    ] {
        secondary.emit_by_name::<()>("released", &[&1i32, &f64::from(x), &f64::from(y)]);
        pump(120);
        let pop = row
            .last_child()
            .unwrap()
            .downcast::<gtk::Popover>()
            .unwrap();
        assert_eq!(app.selected.get(), Some(job.id()));
        assert!(pop.is_mapped());
        assert!(!menu.is_active());
        let (set, point) = pop.pointing_to();
        assert!(set);
        assert_eq!((point.x(), point.y()), (x, y));
        let surface = pop.surface().unwrap().downcast::<gdk::Popup>().unwrap();
        // GTK includes the theme shadow in the native surface geometry.
        let contents = pop.first_child().unwrap();
        let bounds = contents.compute_bounds(&pop).unwrap();
        let anchor = row
            .compute_point(&app.win, &gtk::graphene::Point::new(x as f32, y as f32))
            .unwrap();
        let (dx, dy) = app.win.surface_transform();
        let pointer_x = anchor.x() as i32 + dx as i32;
        let pointer_y = anchor.y() as i32 + dy as i32;
        let left = surface.position_x() + bounds.x().round() as i32;
        let top = surface.position_y() + bounds.y().round() as i32;
        let bottom = top + bounds.height().round() as i32;
        assert!(
            if x <= row.width() / 2 {
                (left - pointer_x).abs() <= 2
            } else {
                (left..=left + bounds.width().round() as i32).contains(&pointer_x)
            },
            "popup at {left}, expected {pointer_x}"
        );
        assert!(
            (top - pointer_y).abs().min((bottom - pointer_y).abs()) <= 2,
            "popup at {top}..{bottom}, expected {pointer_y}"
        );
        pop.popdown();
        pump(150);
        assert!(pop.parent().is_none());
    }
    let keys = controllers
        .iter::<glib::Object>()
        .find_map(|c| c.unwrap().downcast::<gtk::EventControllerKey>().ok())
        .unwrap();
    for (key, mods) in [
        (gdk::Key::Menu, gdk::ModifierType::empty()),
        (gdk::Key::F10, gdk::ModifierType::SHIFT_MASK),
    ] {
        row.grab_focus();
        assert!(keys.emit_by_name::<bool>("key-pressed", &[&key, &0u32, &mods]));
        pump(100);
        assert!(menu.is_active());
        let pop = menu.popover().unwrap();
        assert!(pop.is_mapped());
        assert!(!pop.pointing_to().0, "button retained a pointer anchor");
        menu.popdown();
        pump(150);
        assert!(!pop.is_mapped());
    }
}
