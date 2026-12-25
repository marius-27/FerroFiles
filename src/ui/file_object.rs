//! GObject wrapper so a [`FileEntry`] can live in a GTK list model.

use ferrofiles::model::FileEntry;
use gtk::glib;
use gtk::subclass::prelude::*;

mod imp {
    use std::cell::OnceCell;

    use super::*;

    #[derive(Default)]
    pub struct FileObject {
        pub entry: OnceCell<FileEntry>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FileObject {
        const NAME: &'static str = "FfFileObject";
        type Type = super::FileObject;
    }

    impl ObjectImpl for FileObject {}
}

glib::wrapper! {
    pub struct FileObject(ObjectSubclass<imp::FileObject>);
}

impl FileObject {
    pub fn new(entry: FileEntry) -> Self {
        let object: Self = glib::Object::new();
        let _ = object.imp().entry.set(entry);
        object
    }

    pub fn entry(&self) -> &FileEntry {
        self.imp()
            .entry
            .get()
            .expect("FileObject::new always sets the entry")
    }
}
