// The file order never changes. GtkMultiSelection tracks the identity of every
// selected object across list edits, which materializes the entire torrent on All.
// Keep selection by position instead and let GtkListView request rows as needed.
use super::*;
use gtk::subclass::prelude::*;

pub struct Model {
    count: Cell<u32>,
    name: OnceCell<Box<dyn Fn(usize) -> String>>,
    items: RefCell<HashMap<u32, glib::WeakRef<gtk::StringObject>>>,
    selected: gtk::Bitset,
}

#[glib::object_subclass]
impl ObjectSubclass for Model {
    const NAME: &'static str = "FlowFileModel";
    type Type = FileModel;
    type Interfaces = (gio::ListModel, gtk::SelectionModel);

    fn new() -> Self {
        Self {
            count: Cell::new(0),
            name: OnceCell::new(),
            items: RefCell::default(),
            selected: gtk::Bitset::new_empty(),
        }
    }
}

impl ObjectImpl for Model {}

impl ListModelImpl for Model {
    fn item_type(&self) -> glib::Type {
        gtk::StringObject::static_type()
    }

    fn n_items(&self) -> u32 {
        self.count.get()
    }

    fn item(&self, position: u32) -> Option<glib::Object> {
        if position >= self.count.get() {
            return None;
        }
        // GListModel must return the same object while a caller holds it.
        let mut items = self.items.borrow_mut();
        if let Some(item) = items.get(&position).and_then(glib::WeakRef::upgrade) {
            return Some(item.upcast());
        }
        let name = self.name.get()?(position as usize);
        let item = gtk::StringObject::new(&name);
        let model = self.obj().downgrade();
        item.add_weak_ref_notify_local(move || {
            if let Some(model) = model.upgrade() {
                model.imp().items.borrow_mut().remove(&position);
            }
        });
        items.insert(position, item.downgrade());
        Some(item.upcast())
    }
}

impl SelectionModelImpl for Model {
    fn is_selected(&self, position: u32) -> bool {
        self.selected.contains(position)
    }

    fn selection_in_range(&self, position: u32, count: u32) -> gtk::Bitset {
        let range = gtk::Bitset::new_range(position, count);
        range.intersect(&self.selected);
        range
    }

    fn set_selection(&self, selected: &gtk::Bitset, mask: &gtk::Bitset) -> bool {
        // GTK delegates item, range and bulk operations here. Toggle only the
        // changed bits inside the mask so single-row totals stay incremental.
        let changed = selected.copy();
        changed.difference(&self.selected);
        changed.intersect(mask);
        changed.intersect(&gtk::Bitset::new_range(0, self.count.get()));
        if !changed.is_empty() {
            self.selected.difference(&changed);
            let first = changed.minimum();
            self.obj()
                .selection_changed(first, changed.maximum() - first + 1);
        }
        true
    }
}

glib::wrapper! {
    pub struct FileModel(ObjectSubclass<Model>) @implements gio::ListModel, gtk::SelectionModel;
}

impl FileModel {
    pub(super) fn new(count: u32, name: impl Fn(usize) -> String + 'static) -> Self {
        let model: Self = glib::Object::new();
        model.imp().count.set(count);
        model.imp().name.get_or_init(|| Box::new(name));
        model
    }
}

#[test]
#[ignore = "Run under Xvfb"]
fn file_selection() {
    gtk::init().unwrap();
    let model = FileModel::new(250_000, |i| format!("file-{i}"));
    model.select_all();
    assert!(model.imp().items.borrow().is_empty());
    let last = model.item(249_999).unwrap();
    assert_eq!(model.item(249_999).as_ref(), Some(&last));
    assert!(model.item(250_000).is_none());
    drop(last);
    assert!(model.imp().items.borrow().is_empty());

    let panel = panel(true, 0);
    let list = FileList::new(
        &panel,
        vec![0, 7, 23, 1 << 44],
        Some(&[3, 0, 3, 4]),
        |i| i.to_string(),
        None,
    );
    let add = Button::new();
    list.bind_total(&add);
    let selection = &list.selection;
    assert_eq!(list.selected(), [0, 3]);
    assert!(add.label().unwrap().ends_with("16.0 TiB"));
    selection.unselect_item(3);
    assert!(!add.is_sensitive());
    selection.select_range(1, 2, false);
    assert_eq!(list.selected(), [0, 1, 2]);
    assert!(add.label().unwrap().ends_with("30 B"));
    selection.select_item(2, true);
    assert_eq!(list.selected(), [2]);
    selection.select_item(2, false);
    assert!(add.label().unwrap().ends_with("23 B"));
    selection.unselect_all();
    assert!(!add.is_sensitive());
    selection.select_all();
    assert_eq!(list.selected(), [0, 1, 2, 3]);
    assert!(add.is_sensitive());
}

#[test]
#[ignore = "Run under Xvfb"]
fn file_selection_matches_gtk_and_releases_metadata() {
    gtk::init().unwrap();
    let names = gtk::StringList::default();
    for i in 0..257 {
        names.append(&format!("file-{i}"));
    }
    let reference = gtk::MultiSelection::new(Some(names));
    let source = Rc::new(String::from("file"));
    let weak = Rc::downgrade(&source);
    let model = FileModel::new(257, move |i| format!("{source}-{i}"));
    // Compare selections across word boundaries and overlapping masks.
    for i in 0..257 {
        let start = (i * 73) % 257;
        let len = (1 + i % 67).min(257 - start);
        for selection in [
            reference.upcast_ref::<gtk::SelectionModel>(),
            model.upcast_ref(),
        ] {
            match i % 7 {
                0 => selection.select_all(),
                1 => selection.unselect_range(start, len),
                2 => selection.select_item(start, false),
                3 => selection.select_range(start, len, true),
                4 => selection.unselect_item(start),
                5 => selection.select_range(start, len, false),
                _ => selection.set_selection(
                    &gtk::Bitset::new_range(63, 130),
                    &gtk::Bitset::new_range(start, len),
                ),
            };
        }
        assert!(reference.selection().equals(&model.selection()));
        // GTK leaves bits outside the requested range unspecified.
        let expected = reference.selection_in_range(start, len);
        let actual = model.selection_in_range(start, len);
        for pos in start..start + len {
            assert_eq!(expected.contains(pos), actual.contains(pos));
        }
    }

    // A row held by a recycled widget can outlive the model.
    let row = model
        .item(256)
        .unwrap()
        .downcast::<gtk::StringObject>()
        .unwrap();
    drop(model);
    assert!(weak.upgrade().is_none());
    assert_eq!(row.string(), "file-256");
}
