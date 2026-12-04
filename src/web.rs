fn document() -> Option<web_sys::Document> {
    web_sys::window()?.document()
}

pub(super) fn status(message: &str) {
    if let Some(status) = document().and_then(|doc| doc.get_element_by_id("status")) {
        status.set_text_content(Some(message));
    }
}

pub(super) fn pointer_locked() -> bool {
    document()
        .and_then(|doc| doc.pointer_lock_element())
        .is_some()
}
