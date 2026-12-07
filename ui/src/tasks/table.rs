//! A table whose rows are read again every so often: every process, every service. The
//! rows are put in order here and written over the ones listed, place by place. A list
//! handed rows that change places follows the row at its top, and so scrolls by itself
//! whenever the order changes; this one never sees a row move.

use std::{
    cell::RefCell,
    cmp::Ordering,
    rc::{Rc, Weak},
};

use gtk::{gio, glib, prelude::*, subclass::prelude::*};

/// A column: how wide it is, or None to take the room left; whether it holds numbers, which
/// stand at the right; a row's text in it, and which of two rows comes first.
pub struct Column<T> {
    pub title: &'static str,
    pub width: Option<i32>,
    pub number: bool,
    pub text: fn(&T) -> String,
    pub order: fn(&T, &T) -> Ordering,
}

mod imp {
    use std::cell::{Cell, OnceCell, RefCell};

    use gtk::{glib, graphene, pango, prelude::*, subclass::prelude::*};

    #[derive(Default)]
    pub struct Text {
        pub text: RefCell<String>,
        pub number: Cell<bool>,
        /// The table's, as one of its own for each cell is what this is here to save.
        pub context: OnceCell<pango::Context>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Text {
        const NAME: &'static str = "NekolandTasksText";
        type Type = super::Text;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            class.set_accessible_role(gtk::AccessibleRole::Label);
        }
    }

    impl ObjectImpl for Text {}

    impl WidgetImpl for Text {
        /// A line high, and as wide as its column is.
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let height = match (orientation, self.context.get()) {
                (gtk::Orientation::Vertical, Some(context)) => {
                    let metrics = context.metrics(None, None);
                    (metrics.ascent() + metrics.descent() + pango::SCALE - 1) / pango::SCALE
                }
                _ => 0,
            };
            (height, height, -1, -1)
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let Some(context) = self.context.get() else {
                return;
            };
            let widget = self.obj();
            let layout = pango::Layout::new(context);
            layout.set_text(&self.text.borrow());
            layout.set_width(widget.width() * pango::SCALE);
            layout.set_ellipsize(pango::EllipsizeMode::End);
            if self.number.get() {
                layout.set_alignment(pango::Alignment::Right);
                // Figures of one width, so that a column of them lines up.
                let figures = pango::AttrList::new();
                figures.insert(pango::AttrFontFeatures::new("tnum"));
                layout.set_attributes(Some(&figures));
            }
            let above = (widget.height() - layout.pixel_size().1) as f32 / 2.0;
            snapshot.save();
            snapshot.translate(&graphene::Point::new(0.0, above));
            snapshot.append_layout(&layout, &widget.color());
            snapshot.restore();
        }
    }
}

glib::wrapper! {
    /// A cell's text. A label keeps its text laid out, and a list keeps two hundred rows
    /// ready whatever is seen of them: in labels, that was a third of what the page took.
    /// This lays its text out when it is drawn, and no sooner.
    pub struct Text(ObjectSubclass<imp::Text>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Text {
    /// `number` is whether it holds figures, which stand at the right.
    fn new(context: &gtk::pango::Context, number: bool) -> Self {
        let text: Self = glib::Object::new();
        text.imp().number.set(number);
        let _ = text.imp().context.set(context.clone());
        text
    }

    fn set(&self, text: &str) {
        if *self.imp().text.borrow() == text {
            return;
        }
        self.imp().text.replace(text.to_string());
        self.update_property(&[gtk::accessible::Property::Label(text)]);
        self.queue_draw();
    }
}

/// The cells on screen: the text, the row it shows, and how its column reads a row.
type Cells<T> = Rc<RefCell<Vec<(Text, glib::BoxedAnyObject, fn(&T) -> String)>>>;

pub struct Table<T, K> {
    pub root: gtk::ScrolledWindow,
    pub view: gtk::ColumnView,
    store: gio::ListStore,
    selection: gtk::SingleSelection,
    cells: Cells<T>,
    orders: Vec<(gtk::ColumnViewColumn, fn(&T, &T) -> Ordering)>,
    key: fn(&T) -> K,
    shows: Box<dyn Fn(&T) -> bool>,
    /// Everything read last, listed or not.
    rows: RefCell<Vec<T>>,
}

impl<T: Clone + 'static, K: PartialEq + 'static> Table<T, K> {
    /// `key` tells one row from another; `shows` is whether a row is listed.
    pub fn new(columns: &[Column<T>], key: fn(&T) -> K, shows: impl Fn(&T) -> bool + 'static) -> Rc<Self> {
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let selection = gtk::SingleSelection::builder()
            .model(&store)
            .autoselect(false)
            .can_unselect(true)
            .build();
        let view = gtk::ColumnView::new(Some(selection.clone()));
        let cells: Cells<T> = Rc::default();
        let mut orders = Vec::new();
        for column in columns {
            let factory = gtk::SignalListItemFactory::new();
            let (number, fills) = (column.number, column.width.is_none());
            let context = view.pango_context();
            factory.connect_setup(move |_, cell| {
                let Some(cell) = cell.downcast_ref::<gtk::ListItem>() else {
                    return;
                };
                let text = Text::new(&context, number);
                // The long text at the end is read after the rest.
                if fills {
                    text.add_css_class("dim-label");
                }
                cell.set_child(Some(&text));
            });
            let read = column.text;
            factory.connect_bind(glib::clone!(
                #[strong]
                cells,
                move |_, cell| {
                    let Some(cell) = cell.downcast_ref::<gtk::ListItem>() else {
                        return;
                    };
                    let (Some(text), Some(row)) = (
                        cell.child().and_downcast::<Text>(),
                        cell.item().and_downcast::<glib::BoxedAnyObject>(),
                    ) else {
                        return;
                    };
                    text.set(&read(&row.borrow::<T>()));
                    cells.borrow_mut().push((text, row, read));
                }
            ));
            factory.connect_unbind(glib::clone!(
                #[strong]
                cells,
                move |_, cell| {
                    let child = cell.downcast_ref::<gtk::ListItem>().and_then(|cell| cell.child());
                    cells
                        .borrow_mut()
                        .retain(|(text, ..)| Some(text.upcast_ref::<gtk::Widget>()) != child.as_ref());
                }
            ));
            let shown = gtk::ColumnViewColumn::builder()
                .title(column.title)
                .factory(&factory)
                // What makes the heading something to press; the order itself is made in `list`.
                .sorter(&gtk::CustomSorter::new(|_, _| gtk::Ordering::Equal))
                .resizable(true)
                .expand(fills)
                .build();
            if let Some(width) = column.width {
                shown.set_fixed_width(width);
            }
            view.append_column(&shown);
            orders.push((shown, column.order));
        }
        let root = gtk::ScrolledWindow::builder().vexpand(true).child(&view).build();
        let table = Rc::new(Self {
            root,
            view,
            store,
            selection,
            cells,
            orders,
            key,
            shows: Box::new(shows),
            rows: RefCell::default(),
        });
        if let Some(sorter) = table.view.sorter() {
            let table: Weak<Self> = Rc::downgrade(&table);
            sorter.connect_changed(move |_, _| {
                if let Some(table) = table.upgrade() {
                    table.list();
                }
            });
        }
        table
    }

    /// Sorts by the column at `index`, the most first when `descending`.
    pub fn sort_by(&self, index: usize, descending: bool) {
        self.view.sort_by_column(
            self.orders.get(index).map(|(column, _)| column),
            if descending {
                gtk::SortType::Descending
            } else {
                gtk::SortType::Ascending
            },
        );
    }

    /// Shows `rows` in place of what was read before.
    pub fn update(&self, rows: Vec<T>) {
        self.rows.replace(rows);
        self.list();
    }

    /// Forgets the rows, and with them the widgets that showed them: a page that is not
    /// looked at holds none.
    pub fn clear(&self) {
        self.update(Vec::new());
    }

    /// Lists what was read last again: after the search or the order changed, or after a
    /// reading.
    pub fn list(&self) {
        let selected = self.selected(self.key);
        let mut rows: Vec<T> = self.rows.borrow().iter().filter(|row| (self.shows)(row)).cloned().collect();
        let sorter = self.view.sorter().and_downcast::<gtk::ColumnViewSorter>();
        let by = sorter.as_ref().and_then(|sorter| sorter.primary_sort_column());
        if let Some((_, order)) = self.orders.iter().find(|(column, _)| Some(column) == by.as_ref()) {
            if sorter.is_some_and(|sorter| sorter.primary_sort_order() == gtk::SortType::Descending) {
                rows.sort_by(|a, b| order(b, a));
            } else {
                rows.sort_by(|a, b| order(a, b));
            }
        }
        let place = selected.and_then(|selected| rows.iter().position(|row| (self.key)(row) == selected));
        let (listed, count) = (self.store.n_items(), rows.len() as u32);
        let mut added = Vec::new();
        for (place, row) in rows.into_iter().enumerate() {
            match self.store.item(place as u32).and_downcast::<glib::BoxedAnyObject>() {
                Some(shown) => *shown.borrow_mut::<T>() = row,
                None => added.push(glib::BoxedAnyObject::new(row)),
            }
        }
        if count < listed {
            self.store.splice(count, listed - count, &[] as &[glib::BoxedAnyObject]);
        }
        self.store.extend_from_slice(&added);
        // The selection is of a place, and what was selected may be at another now.
        self.selection
            .set_selected(place.map_or(gtk::INVALID_LIST_POSITION, |place| place as u32));        for (text, row, read) in self.cells.borrow().iter() {
            text.set(&read(&row.borrow::<T>()));
        }
    }

    /// Something read from the selected row.
    pub fn selected<R>(&self, read: impl FnOnce(&T) -> R) -> Option<R> {
        let row = self.selection.selected_item().and_downcast::<glib::BoxedAnyObject>()?;
        let read = read(&row.borrow::<T>());
        Some(read)
    }

    pub fn connect_selected(&self, changed: impl Fn() + 'static) {
        self.selection.connect_selected_item_notify(move |_| changed());
    }
}
